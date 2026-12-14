//! Executor struct and core spin methods.

use core::{marker::PhantomData, mem::MaybeUninit};
#[cfg(feature = "param-store")]
use nros_params::ParameterServerOps as _; // phase-515 R10 stage 2

use nros_core::{RosMessage, RosService, ViewableMessage};
use nros_rmw::{QoSProfile, ServiceInfo, Session, TopicInfo, TransportError};

use crate::{
    session,
    timer::{TimerCallInfo, TimerDuration},
};

#[cfg(feature = "safety-e2e")]
use super::arena::{
    SubSafetyEntry, sub_safety_has_data, sub_safety_pre_sample, sub_safety_try_process,
};
#[cfg(feature = "rmw-cffi")]
use super::types::ExecutorConfig;
use super::types::{ENTRY_IDLE_BUDGET, ENTRY_POLL_BUDGET};
// phase-427 — unconditional: `spin_forever` takes `SpinOptions` and is not
// `alloc`-gated (a bare-metal entry is exactly the caller that needs it).
use super::{
    arena::{
        BufferStrategy, CallbackMeta, DeviceEntry, EntryKind, GuardConditionEntry,
        ServiceClientCallbackEntry, ServiceClientRawArenaEntry, ServiceClientSendHeader, SrvEntry,
        SrvRawEntry, SubBufferedEntry, SubBufferedRawCEntry, SubBufferedRawEntry,
        SubBufferedRawInfoCEntry, SubBufferedRawInfoEntry, SubBufferedRawMsgInfoEntry,
        SubBufferedTypedCEntry, SubBufferedViewEntry, SubInfoEntry, SubInplaceEntry,
        TimerClockSource, TimerEntry, TimerHeader, TimerOverrunPolicy, TraceName, always_ready,
        buffered_region_size, device_has_data, device_pre_sample, device_try_process, drop_entry,
        guard_has_data, guard_try_process, no_pre_sample, service_client_callback_try_process,
        service_client_raw_try_process, srv_has_data, srv_raw_has_data, srv_raw_try_process,
        srv_try_process, srv_try_process_with_info, sub_buffered_has_data,
        sub_buffered_raw_c_has_data, sub_buffered_raw_c_try_process, sub_buffered_raw_has_data,
        sub_buffered_raw_info_c_has_data, sub_buffered_raw_info_c_try_process,
        sub_buffered_raw_info_has_data, sub_buffered_raw_info_try_process,
        sub_buffered_raw_msg_info_has_data, sub_buffered_raw_msg_info_try_process,
        sub_buffered_raw_try_process, sub_buffered_try_process, sub_buffered_typed_c_has_data,
        sub_buffered_typed_c_try_process, sub_buffered_view_has_data,
        sub_buffered_view_try_process, sub_info_has_data, sub_info_pre_sample,
        sub_info_try_process, sub_inplace_has_data, sub_inplace_try_process, timer_try_process,
    },
    node::NodeHandle,
    spsc_ring::SpscRing,
    triple_buffer::TripleBuffer,
    types::{
        ExecutorSemantics, GuardCondition, HandleId, InvocationMode, NodeError,
        RawMessageDeserializeFn, RawResponseCallback, RawServiceCallback,
        RawServiceRequestIdCallback, RawSubscriptionCallback, RawSubscriptionInfoCallback,
        ReadinessSnapshot, SpinOnceResult, SpinOptions, SpinPeriodPollingResult, Trigger,
        TypedSubscriptionCallback,
    },
};

// ============================================================================
// phase-456 W8 — one subscription registration, stated as one value
// ============================================================================

// Issue 3041.
/// The `/parameter_events` messages one flush could not publish, by cause.
#[cfg(feature = "param-services")]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParameterEventsLost {
    /// The change log filled between two flushes.
    pub log_full: u32,
    /// An event did not fit the reply buffer.
    pub too_big: u32,
    /// The publish failed.
    pub publish_failed: u32,
}

#[cfg(feature = "param-services")]
impl ParameterEventsLost {
    fn any(&self) -> bool {
        self.log_full > 0 || self.too_big > 0 || self.publish_failed > 0
    }
}

/// What a subscription registration STATES — phase-456 W8.
///
/// The thirteen `register_subscription_*` / `add_arena_subscription_*` entry
/// points differ in their DELIVERY SHAPE (typed, raw, borrowed, with-info,
/// validated) and used to differ in their LANGUAGE, and each re-derived the
/// same prologue from positional parameters: node identity, topic info, the
/// declared-depth check, the backend call. Twelve copies of it, and exactly
/// ONE of them asked the backend whether it dispatches in place.
///
/// This is that prologue's argument, as one value. A struct rather than nine
/// parameters because the fields are independently optional and a caller must
/// be able to say "I state nothing here" without reordering a call — the same
/// reason `DescriptorInputs` is a struct one layer up.
///
/// Two of its fields are the axes phase-456 W8 found under issue 1319's five
/// rows: [`backend_hint`](Self::backend_hint) is "does this site know the
/// type's bound", and [`in_place_capable`](Self::in_place_capable) is what
/// lets `Executor::open_subscription` ask the third axis once, for every
/// caller, in every language.
pub(crate) struct SubscriptionRequest<'a> {
    /// `None` is the legacy single-node path: identity comes from the
    /// executor's own name and namespace and the session is slot 0.
    pub(crate) node_id: Option<super::node_record::NodeId>,
    pub(crate) topic_name: &'a str,
    pub(crate) type_name: &'a str,
    pub(crate) type_hash: &'a str,
    pub(crate) qos: QoSProfile,
    /// Bytes the CALL SITE says it expects to receive, for the BACKEND's
    /// payload size class (phase-231 / RFC-0038, phase-402 W2).
    ///
    /// `None` — and, for a C caller whose ABI spells it `0`, a zero — means
    /// "this site stated nothing", which is a different claim from "zero
    /// bytes": `with_rx_buffer_hint(0)` would be the second.
    pub(crate) backend_hint: Option<usize>,
    /// Bytes ONE receive slot claims from the arena, already derived by the
    /// caller that has the type.
    ///
    /// Not the same number as [`Self::backend_hint`] — the typed Rust path
    /// hints the type's bound and sizes the slot from
    /// `default_subscription_rx_bytes`, which may differ — so both travel.
    /// Ignored entirely when [`SubscriptionOpen::in_place`] comes back true.
    pub(crate) slot_bytes: usize,
    /// Can THIS delivery shape dispatch out of the backend's own receive slot?
    ///
    /// A property of the shape, not of the backend: `process_raw_in_place`
    /// hands the callback borrowed BYTES and nothing else, so a shape that
    /// must also deliver a wire attachment (`_info`), an integrity status
    /// (`_validated` / `_safety`) or a `MessageInfo` cannot use it however
    /// capable the backend is. Stated per call site so an omission is a line
    /// someone wrote rather than a question nobody asked — which is exactly
    /// what the C path was before W8.
    pub(crate) in_place_capable: bool,
}

/// The result of `Executor::open_subscription`: a claimed slot, a live backend
/// subscriber, and the ONE answer to the in-place question.
pub(crate) struct SubscriptionOpen {
    /// The claimed entry slot. Claimed BEFORE the fallible work, per
    /// `Executor::emplace_entry`'s rule.
    pub(crate) slot: usize,
    pub(crate) handle: session::RmwSubscriber,
    /// **The only place in this crate that
    /// `Subscription::supports_process_in_place` is read.**
    ///
    /// Before phase-456 W8 the read lived inside
    /// `register_subscription_buffered_on`, which is the Rust typed path and
    /// only that: every C and C++ subscription on zenoh or XRCE therefore
    /// allocated a receive region the backend does not need, at the same order
    /// as issue 1340's ~9.7 KiB per subscription. The irony phase-456 W8
    /// measured is that the C callback is the BETTER candidate —
    /// `RawSubscriptionCallback` is already `(const uint8_t*, size_t, void*)`,
    /// a borrowed-bytes signature, where the Rust typed path has to produce an
    /// owned `&M` from somewhere.
    pub(crate) in_place: bool,
    /// [`SubscriptionRequest::slot_bytes`], carried through so a caller's arena
    /// arithmetic reads ONE local rather than re-deriving it.
    pub(crate) slot_bytes: usize,
    /// The QoS the backend was actually given — phase-454 W13 through
    /// phase-456 W8.
    ///
    /// NOT the caller's `req.qos`. `declared_qos::honour` REWRITES the depth
    /// when the system declared one, and the twelve prologues this function
    /// replaced each passed that rewritten value on to the entry they built.
    /// Returning it is what keeps that true with one honouring site: a caller
    /// that stored `req.qos` instead would size its entry from a depth the
    /// backend never saw, and nothing would fail — the subscription would
    /// simply hold a different number of samples than the build reserved for
    /// it.
    pub(crate) qos: QoSProfile,
}

// ============================================================================
// Phase 8 — callback registration event (paired stubs)
// ============================================================================
//
// `docs/design/callback_tracing.rst`. Paired stubs (the `entry_sched_tasks.rs`
// idiom) so `emplace_entry` reads identically whether or not the feature is
// on, and the `#[cfg]` lives in exactly one place.

/// Emit nros_callback_register(handle, kind, name) for a newly installed
/// executor entry.
#[cfg(feature = "trace-callbacks")]
#[inline]
fn trace_register(slot: usize, kind: EntryKind, name: TraceName<'_>) {
    super::callback_trace::register(slot, kind, name);
}

#[cfg(not(feature = "trace-callbacks"))]
#[inline]
fn trace_register(_slot: usize, _kind: EntryKind, _name: TraceName<'_>) {}

// ============================================================================
// Executor::open() factory method
// ============================================================================

/// phase-271 / phase-392 W6 — the `'static` `u64` backing the `alloc`
/// convenience constructors borrow, sized to `sizing`.
///
/// **The named static first, the heap second.** phase-271 made this a
/// `Box::leak`, and a leak has no symbol: `mem-report` reads an ELF's symbol
/// table, so the largest single RAM consumer of every Rust image was the one
/// thing the memory instrument could not see (RFC-0002 § 4.4b). It is served
/// from `executor::backing::EXECUTOR_BACKING` now — same bytes, same
/// executor-lifetime reservation, in `.bss` where the linker can print them and
/// out of the allocator arena that used to pay for them.
///
/// The heap arm is still reached, and both cases are legitimate rather than
/// degraded: a SECOND executor opened through an `alloc` convenience
/// constructor, and an entry sized past the build-time default. A sched-task boot's
/// spawned sched tasks are NOT that second executor any more: they open over the
/// entry's `SchedTaskExecutorBacking` slots (`open_with_session_slot`, issue 1571). Neither is an error, so neither
/// warns — `report_arena_headroom` is where an over-provisioned executor gets
/// told about itself, and a duplicate line here would just be noise.
///
/// `alloc`-only — no_std-no-alloc entries supply their own `static`/stack
/// backing via `open_in` / `from_session_in`.
#[cfg(feature = "alloc")]
fn default_backing(sizing: super::storage::ExecutorSizing) -> &'static mut [MaybeUninit<u64>] {
    let words = sizing.u64_len();
    match super::backing::take(words) {
        Some(backing) => backing,
        None => alloc::boxed::Box::leak(alloc::boxed::Box::new_uninit_slice(words)),
    }
}

/// Issue 2579 — run a fallible open over a default backing, and give the
/// backing back if the open fails.
///
/// A board that boots before its Agent retries `Executor::open` until the
/// session comes up. With a bare `default_backing` each failed attempt kept
/// what it claimed: the first one the static reservation (latched for the
/// life of the process), every later one a fresh `Box::leak` of a default
/// executor's worth (~87 KB on Cortex-M). That panicked a small heap on the
/// second retry. Now a failure re-arms the static's latch, or frees the heap
/// block, so the N-th attempt costs what the first did.
///
/// It is sound because an `Err` leaves nothing over the backing. Every
/// `open*_in` either fails before `from_session_in` builds an executor on it
/// (backend selection, session open), or drops that executor on the way out
/// (`open_multi_in`'s extra sessions). `Executor`'s `Drop` tears down every
/// arena entry, and clears `wake_ctx`, the one pointer it hands the backend,
/// last. `NodeError` holds no borrow. So once `open` returns `Err`, no
/// reference into the slice exists, which is what `give_back` requires.
///
/// Issue 2576 — on success the executor takes the backing into its
/// `owned_backing`, so dropping it gives the backing back the same way, and a
/// board that re-opens after a lost session reuses it.
///
/// Issue 3008 -- `open` receives the backing's raw pointer too, and an executor
/// it opens takes the backing as its `owned_backing` itself. This function
/// then only forwards the result, so it holds no executor of its own: it used
/// to patch the field into a local `Result` it returned, which put an
/// executor-sized copy in every frame that inlined it.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
fn with_default_backing(
    sizing: super::storage::ExecutorSizing,
    open: impl FnOnce(
        &'static mut [MaybeUninit<u64>],
        *mut [MaybeUninit<u64>],
    ) -> Result<Executor<'static>, NodeError>,
) -> Result<Executor<'static>, NodeError> {
    let backing: *mut [MaybeUninit<u64>] = default_backing(sizing);
    // SAFETY: `backing` came from `default_backing` as a unique `&'static mut`;
    // this is that same borrow, passed on. It is not touched again unless the
    // open fails (below).
    let result = open(unsafe { &mut *backing }, backing);
    if result.is_err() {
        // SAFETY: the open failed, so (see above) no reference into `backing`
        // survives it, and it is the block `default_backing` handed out.
        unsafe { super::backing::release_default_backing(backing) }
    }
    result
}

/// Issue 3008 -- what [`Executor::open_owning`] does with a default backing
/// block: nothing, for a caller's own backing ([`NoHandoff`]); for a block
/// `default_backing` handed out ([`DefaultHandoff`]), give it back on a failed
/// open and make the executor own it on success.
///
/// A TYPE parameter, not an `Option` argument, so an `open_in`-only image
/// instantiates the no-op and never names `release_default_backing` (or the
/// default backing static behind it): `check-template-copy-out` refuses an
/// image that opens over its own storage and still links the default backing.
#[cfg(feature = "rmw-cffi")]
trait OpenHandoff: Copy {
    /// # Safety
    /// The open failed, so nothing has been built over the backing.
    unsafe fn give_back_on_failure(self);
    /// # Safety
    /// `exec` is the executor just opened over this handoff's backing.
    unsafe fn take(self, exec: &mut Executor<'_>);
}

/// A caller's own backing: nothing to give back or take.
#[cfg(feature = "rmw-cffi")]
#[derive(Clone, Copy)]
struct NoHandoff;

#[cfg(feature = "rmw-cffi")]
impl OpenHandoff for NoHandoff {
    unsafe fn give_back_on_failure(self) {}
    unsafe fn take(self, _exec: &mut Executor<'_>) {}
}

/// A block `default_backing` handed out.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
#[derive(Clone, Copy)]
struct DefaultHandoff(*mut [MaybeUninit<u64>]);

#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
impl OpenHandoff for DefaultHandoff {
    // Out of line, both: inlined, the release and the hand-off grew
    // `open_owning`'s frame by ~0.4 KB on thumbv7m (issue 3008).
    #[cold]
    #[inline(never)]
    unsafe fn give_back_on_failure(self) {
        // SAFETY: the trait's contract -- the block came from
        // `default_backing` and no reference into it survives.
        unsafe { super::backing::release_default_backing(self.0) }
    }
    #[inline(never)]
    unsafe fn take(self, exec: &mut Executor<'_>) {
        // SAFETY: the trait's contract.
        unsafe { take_default_backing(exec, self.0) }
    }
}

/// Issue 2576 — the executor opened over a `default_backing` block owns it
/// now, and hands it back on drop.
///
/// # Safety
/// `backing` came from `default_backing`, and `exec` is the executor opened
/// over it.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
unsafe fn take_default_backing(exec: &mut Executor<'_>, backing: *mut [MaybeUninit<u64>]) {
    // SAFETY: forwarded from this fn's contract.
    exec.owned_backing = unsafe { super::backing::OwnedBacking::owned(backing) };
}

#[cfg(feature = "rmw-cffi")]
impl<'s> Executor<'s> {
    /// Open a new executor session over caller-supplied `backing`,
    /// sized by `sizing` (per-entry sizing). The core, non-generic sized entry
    /// point: the `alloc` [`open`](Self::open) convenience leaks a default
    /// backing and delegates here, and the `nros::main!` macro emits a backing
    /// sized to the entry's own entity count.
    ///
    /// Auto-registers the cffi vtable for whichever
    /// backend the build was configured for, mirroring the C++ side's
    /// `#ifdef NROS_RMW_<NAME>` fan-out in `<rclcpp/node.hpp>`. The
    /// runtime's atomic vtable slot is idempotent: a re-call of any
    /// backend's `register()` is a no-op, so the fan-out below is safe
    /// to invoke on every `Executor::open` (cheaper than a `Once` and
    /// doesn't pull in `std::sync` for no_std targets).
    ///
    /// Connects to the middleware at the locator specified in `config`.
    ///
    /// # Safety
    /// `backing` must be ≥ `sizing.u64_len()` words, live for `'s`, and be
    /// otherwise untouched while the executor lives (see
    /// [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in)).
    pub unsafe fn open_in(
        config: &ExecutorConfig<'_>,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Result<Self, NodeError> {
        // SAFETY: forwarded from this fn's contract; the backing is the
        // caller's, and there is no external slot.
        unsafe { Self::open_owning(config, backing, sizing, NoHandoff, None) }
    }

    /// [`open_in`](Self::open_in), with the owned session written into a slot
    /// the caller keeps outside the backing (see
    /// [`open_multi_in_with_session_slot`](Self::open_multi_in_with_session_slot)).
    ///
    /// # Safety
    /// As [`open_in`](Self::open_in), and `session_slot` as
    /// `open_multi_in_with_session_slot` requires.
    pub(crate) unsafe fn open_in_with_session_slot(
        config: &ExecutorConfig<'_>,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
        session_slot: Option<core::ptr::NonNull<MaybeUninit<session::ConcreteSession>>>,
    ) -> Result<Self, NodeError> {
        // SAFETY: forwarded from this fn's contract.
        unsafe { Self::open_owning(config, backing, sizing, NoHandoff, session_slot) }
    }

    /// The body of [`open_in`](Self::open_in) and of the `alloc`
    /// [`open`](Self::open): opens the session and builds the executor. With a
    /// [`DefaultHandoff`], `backing` is that block (from `default_backing`) and
    /// the executor takes it as its `owned_backing`.
    ///
    /// Out of line on purpose (issue 3008). Inlined, its session, its table
    /// layout, its log buffers and the executor copies landed in whatever frame
    /// opened an executor (about 5.9 KB on thumbv7m, in a task's run closure).
    /// Here they live in one bounded frame the max-frame gate sees, and the
    /// executor is returned straight into the caller's result.
    ///
    /// # Safety
    /// As [`open_in`](Self::open_in), and
    /// `handoff` as [`OpenHandoff`] requires: a [`DefaultHandoff`]'s block is
    /// the one `backing` borrows. A failed open gives that block back, as
    /// [`with_default_backing`] does for the other default-backed opens.
    #[inline(never)]
    unsafe fn open_owning<H: OpenHandoff>(
        config: &ExecutorConfig<'_>,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
        handoff: H,
        session_slot: Option<core::ptr::NonNull<MaybeUninit<session::ConcreteSession>>>,
    ) -> Result<Self, NodeError> {
        // Phase 128.A.3 / 249 P4b.1 — manifest-driven backend selection.
        //
        // Every linked backend self-registered via its `.init_array`
        // ctor before `main` (RFC-0042 §D3.3), so the registry is
        // already populated — no runtime section walk.
        //
        // 1. Honour `config.rmw` — the caller's explicit backend selection,
        //    mirroring ROS 2's `RMW_IMPLEMENTATION`. On a hosted build
        //    `nros::ExecutorConfigEnvExt::from_env` / `nros::env::resolve_hosted`
        //    fill it from `$NROS_RMW`; issue 0687 moved that read to the edge,
        //    because reading a process environment is what kept `std` in this
        //    crate and an RTOS image has no environment to read.
        // 2. With no selector, pick the unique registered backend.
        //    Zero registered → `NoBackend`; more than one →
        //    `Ambiguous` (user must select one, or use
        //    `Executor::open_multi`).
        let selector = config.rmw;
        match nros_rmw_cffi::resolve_backend(selector.map(str::as_bytes)) {
            nros_rmw_cffi::BackendResolution::Single(_) => {}
            // Issue 0436 — these are SELECTION outcomes, not transport failures,
            // and calling them `ConnectionFailed` actively misleads: a PX4 bridge
            // that registered two backends reported "connection failed", which
            // reads as a router/network problem and was chased as one. Nothing is
            // connected at this point — the resolver has not chosen a backend yet.
            //
            // The variant still collapses into `NodeError::Transport` (the enum has
            // no selection arm, and adding one is an ABI change across the C/C++
            // seams), but `InvalidConfig` at least says "your configuration is
            // unresolvable", and the std-gated line below names WHICH outcome.
            other => {
                log_backend_unresolved(other);
                // SAFETY: nothing has been built over the backing yet.
                unsafe { handoff.give_back_on_failure() };
                return Err(NodeError::Transport(TransportError::InvalidConfig));
            }
        }

        // RFC-0109 D8 — the image's baked session properties, opened out of
        // line (`open_primary_session`).
        let session = open_primary_session(config, selector).map_err(|e| {
            // Issue 0465 — do not relabel. This used to discard the backend's
            // error and report `ConnectionFailed` for every open failure, so an
            // exhausted session pool (`InvalidConfig`) and a router that is not
            // there produced the same sentence. Same lesson as the selection
            // arm above: say which failure happened.
            log_session_open_failed(&e);
            // SAFETY: the session did not open, so nothing has been built over
            // the backing yet.
            unsafe { handoff.give_back_on_failure() };
            NodeError::Transport(e)
        })?;
        // SAFETY: forwarded from this fn's contract — `backing`/`sizing` sized
        // + alive for `'s`.
        let mut executor = unsafe {
            Self::from_session_in_with_session_slot(session, backing, sizing, session_slot)
        };
        {
            // `config.clock_us` overrides the constructor's platform default
            // (issue: assigning `None` here clobbered it and re-enabled the
            // credit-the-requested-timeout fallback).
            if let Some(clock) = config.clock_us {
                executor.clock_us_fn = Some(clock);
                executor.last_spin_end_us = Some(clock());
            }
            // issue 0671 — the SAME rule as `clock_us` directly above, which is
            // why that one is guarded: a config that does not SPECIFY an epoch
            // must not be read as "this target HAS no epoch". Assigning `None`
            // here clobbered the constructor's platform default
            // (`Some(default_epoch_us)`), and `ExecutorConfig::new` — the path
            // `nros::init_*` + `ctx.config()` takes — leaves `epoch_us: None`,
            // so EVERY hosted node built that way silently lost its wall clock.
            // With no epoch, `Node::subscription` never attaches the age cell
            // (it needs `(STAMP_OFFSET, epoch)` both `Some`), so a baked
            // `max_age_ms` contract becomes a silently-dead monitor — the exact
            // outcome RFC-0052 says must never happen. The rate monitor rides
            // the GUARDED `clock_us_fn` and kept working, which is why only the
            // age half went quiet.
            if let Some(epoch) = config.epoch_us {
                executor.epoch_us_fn = Some(epoch);
            }
        }
        executor.set_node_identity(config.node_name, config.namespace);
        // Issue 0656 — beside the identity, for the same reason: an entity needs
        // both to be addressable, and this half used to be dropped here.
        executor.domain_id = config.domain_id;
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        executor.install_wake_signal_on_primary();
        // Phase 277 W2.c — readiness marker for E2E harnesses. This is the
        // single call-through `open()`/`open_sized()` share, so it fires on
        // every platform that reaches here (native, freertos, zephyr,
        // threadx, …) regardless of which RMW backend or board owns the
        // boot path. It replaces the per-example synthetic
        // `log::info!("Publishing messages")` markers W4 removes — those
        // only proved a callback had fired at least once; this line proves
        // the session itself is up, before any node/callback exists.
        //
        // STABILITY CONTRACT: the leading `"nros: session open"` text is
        // load-bearing — test harnesses grep for it verbatim. Keep it
        // stable even if the trailing `(rmw=...)` detail changes.
        // SAFETY: this fn's contract.
        unsafe { handoff.take(&mut executor) };
        #[cfg(feature = "log")]
        log_session_open(selector);
        Ok(executor)
    }
}

/// Issue 3008 -- the session open of [`Executor::open_owning`], out of line.
/// RFC-0109 D8's baked session properties are collected into a
/// `MAX_SESSION_PROPERTIES`-row table (256 B on a 32-bit target) for the
/// call; inlined, that table and the `RmwConfig` sat in `open_owning`'s frame
/// for the whole open and put it over `max_frame` on FreeRTOS. Here they live
/// only for the call that needs them.
#[cfg(feature = "rmw-cffi")]
#[inline(never)]
fn open_primary_session(
    config: &ExecutorConfig<'_>,
    selector: Option<&str>,
) -> Result<session::ConcreteSession, TransportError> {
    use nros_rmw::Rmw;
    // The image's baked session properties (its bringup's own
    // `rmw/<backend>` file, lowered at build time).
    super::session_props::with_session_properties(&[], |properties| {
        let rmw_config = nros_rmw::RmwConfig {
            locator: config.locator,
            mode: config.mode,
            domain_id: config.domain_id,
            node_name: config.node_name,
            namespace: config.namespace,
            properties,
        };
        if let Some(name) = selector {
            // Selector path: route to the specific named backend so
            // the env-var-disambiguated outcome matches what the
            // resolver identified.
            nros_rmw_cffi::CffiRmw::open_with_rmw(name, &rmw_config)
        } else {
            nros_rmw_cffi::CffiRmw.open(&rmw_config)
        }
    })
}

// Issue 3008 -- the open's log lines, out of line: each formats into a
// stack buffer, and inlined they put those buffers in the open's frame on the
// path that does not log.

#[cfg(feature = "rmw-cffi")]
#[cold]
#[inline(never)]
fn log_backend_unresolved(other: nros_rmw_cffi::BackendResolution) {
    let why: &str = match other {
        nros_rmw_cffi::BackendResolution::NoBackend => "no RMW backend is registered",
        nros_rmw_cffi::BackendResolution::Ambiguous => {
            "more than one RMW backend is registered and no \
             $NROS_RMW selector was set — name one (e.g. \
             NROS_RMW=uorb), or open per-backend sessions"
        }
        nros_rmw_cffi::BackendResolution::Unknown => {
            "$NROS_RMW names a backend that is not registered"
        }
        nros_rmw_cffi::BackendResolution::Single(_) => unreachable!(),
    };
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "cannot select an RMW backend — {why}"
    );
}

#[cfg(feature = "rmw-cffi")]
#[cold]
#[inline(never)]
fn log_session_open_failed(e: &TransportError) {
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "RMW session open failed — {e:?}"
    );
}

#[cfg(all(feature = "rmw-cffi", feature = "log"))]
#[inline(never)]
fn log_session_open(selector: Option<&str>) {
    if let Some(name) = selector {
        log::info!("nros: session open (rmw={name})");
    } else {
        log::info!("nros: session open");
    }
}

#[cfg(all(feature = "rmw-cffi", feature = "alloc"))]
impl Executor<'static> {
    /// Open a new executor session using the active RMW backend, at the
    /// build-time default sizing. Convenience over
    /// [`open_in`](Self::open_in): leaks a default-sized backing (executor-
    /// lifetime) so existing callers keep the zero-storage-arg signature.
    /// Per-entry sizing goes through `open_in` / the `nros::main!` macro.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let config = ExecutorConfig::from_env().node_name("my_node");
    /// let mut executor = Executor::open(&config)?;
    /// ```
    pub fn open(config: &ExecutorConfig<'_>) -> Result<Self, NodeError> {
        Self::open_sized(config, super::storage::ExecutorSizing::DEFAULT)
    }

    /// Like [`open`](Self::open) but sized to a caller-supplied
    /// `sizing` (its own declared topology) instead of the build-time default.
    /// The `alloc` entry point the `nros::main!` macro's native board path uses
    /// to size a fat entry (>default `MAX_CBS` callbacks) without a
    /// workspace-global `NROS_EXECUTOR_MAX_CBS`. Leaks a `sizing`-sized backing
    /// (executor-lifetime); no-alloc entries use `open_in` with their own static.
    // Issue 3008 -- out of line, so the frame that opens an executor holds only
    // the result it receives, not this function's copy of it as well.
    #[inline(never)]
    pub fn open_sized(
        config: &ExecutorConfig<'_>,
        sizing: super::storage::ExecutorSizing,
    ) -> Result<Self, NodeError> {
        // Issue 2845 -- this opens its own session, so the backing it allocates
        // carves the owned-session slot whatever `sizing` said.
        let sizing = sizing.owning();
        let raw: *mut [MaybeUninit<u64>] = default_backing(sizing);
        // SAFETY: the backing is exactly `sizing.u64_len()` words, `'static`,
        // uniquely owned by the returned executor, and `open_owning` gives it
        // back on a failed open. A tail call, not `with_default_backing`: that
        // inspects the result before returning it, which kept a copy of it here.
        unsafe { Self::open_owning(config, &mut *raw, sizing, DefaultHandoff(raw), None) }
    }

    /// Explicit per-backend session declaration for
    /// bridge mode. `specs[0]` becomes the primary session; `specs[1..]`
    /// open as extras keyed by RMW name. After construction, every
    /// `create_node_on(name, rmw)` call dispatches to whichever
    /// session was opened under that RMW name (or, when the rmw name
    /// matches the primary, the primary session itself).
    ///
    /// Single-backend callers should keep using
    /// [`open`](Self::open) — this entry costs an extra
    /// `open_with_rmw` per spec and adds no value when only one
    /// backend is linked.
    ///
    /// `$NROS_RMW` env is ignored: bridge mode wants explicit names.
    ///
    /// Default-sized `alloc` convenience over
    /// [`open_multi_in`](crate::executor::ffi::ExecutorFfi::open_multi_in) (leaks a default backing).
    #[cfg(feature = "rmw-cffi")]
    pub fn open_multi(specs: &[SessionSpec<'_>]) -> Result<Self, NodeError> {
        let sizing = super::storage::ExecutorSizing::DEFAULT.owning();
        // SAFETY: the backing is exactly `sizing.u64_len()` words, `'static`;
        // a failed open gives it back.
        with_default_backing(sizing, |backing, raw| {
            let mut result = unsafe { Self::open_multi_in(specs, backing, sizing) };
            if let Ok(exec) = result.as_mut() {
                // SAFETY: `raw` is the block `backing` borrows, from
                // `default_backing`, and `exec` was opened over it.
                unsafe { take_default_backing(exec, raw) };
            }
            result
        })
    }

    /// Open the Executor against a specific RMW
    /// backend by name. Selects from the named registry (Phase
    /// 104.B.2). `rmw_name` must match one of the names a backend
    /// registered under (`"zenoh"`, `"cyclonedds"`, `"xrce"`, …).
    ///
    /// Equivalent to [`Executor::open`] when the registry has exactly
    /// one backend (the default-backend fast path). Use this entry
    /// point in multi-backend builds where `Executor::open` would
    /// pick the first-registered slot.
    ///
    /// Single-Executor multi-Node multi-RMW (the long-term Design X
    /// (the long-term multi-backend bridge design) is
    /// follow-up work.
    ///
    /// Default-sized `alloc` convenience over
    /// [`open_with_rmw_in`](Self::open_with_rmw_in) (leaks a default backing).
    #[cfg(feature = "rmw-cffi")]
    pub fn open_with_rmw(rmw_name: &str, config: &ExecutorConfig<'_>) -> Result<Self, NodeError> {
        let sizing = super::storage::ExecutorSizing::DEFAULT.owning();
        // SAFETY: the backing is exactly `sizing.u64_len()` words, `'static`;
        // a failed open gives it back.
        with_default_backing(sizing, |backing, raw| {
            let mut result = unsafe { Self::open_with_rmw_in(rmw_name, config, backing, sizing) };
            if let Ok(exec) = result.as_mut() {
                // SAFETY: `raw` is the block `backing` borrows, from
                // `default_backing`, and `exec` was opened over it.
                unsafe { take_default_backing(exec, raw) };
            }
            result
        })
    }
}

// phase-271 — no-alloc sized cores for the bridge/named open paths. In
// `impl<'s>` (not the `'static` alloc block) so they stay available in
// `rmw-cffi`-without-`alloc` builds (e.g. the `nros-bridge` no_std default),
// which is where `open_multi`/`open_with_rmw` lived before.
#[cfg(feature = "rmw-cffi")]
impl<'s> Executor<'s> {
    /// Per-entry-sized [`open_multi`](Self::open_multi): carves `backing` for
    /// the executor's tables instead of leaking a default one.
    ///
    /// # Safety
    /// `backing`/`sizing` as in [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in).
    pub(crate) unsafe fn open_multi_in(
        specs: &[SessionSpec<'_>],
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Result<Self, NodeError> {
        // SAFETY: forwarded from this fn's contract; no external slot.
        unsafe { Self::open_multi_in_with_session_slot(specs, backing, sizing, None) }
    }

    /// [`open_multi_in`](Self::open_multi_in), with the owned session written
    /// into `session_slot` when the caller keeps it OUTSIDE the backing: the
    /// C++ context, whose executor's backing is the C executor's `_opaque` and
    /// must not grow. `None` uses the backing's own slot, if its
    /// sizing carves one.
    ///
    /// # Safety
    /// As [`open_multi_in`](Self::open_multi_in), and `session_slot` as
    /// `SessionStore::owned` requires: derived by a raw field projection from
    /// a raw pointer, never through a reference to its container.
    pub(crate) unsafe fn open_multi_in_with_session_slot(
        specs: &[SessionSpec<'_>],
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
        session_slot: Option<core::ptr::NonNull<MaybeUninit<session::ConcreteSession>>>,
    ) -> Result<Self, NodeError> {
        // Phase 249 P4b.1 — backends self-registered via their
        // `.init_array` ctor before `main`; no runtime section walk.
        let primary = specs
            .first()
            .ok_or(NodeError::Transport(TransportError::ConnectionFailed))?;
        let primary_session =
            nros_rmw_cffi::CffiRmw::open_with_rmw(primary.rmw, &primary.to_rmw_config())
                .map_err(NodeError::Transport)?;
        // SAFETY: forwarded from this fn's contract.
        let mut executor = unsafe {
            Self::from_session_in_with_session_slot(primary_session, backing, sizing, session_slot)
        };
        executor.set_node_identity("", "/");
        // Phase 156 — see `Executor::open` for primary-identity
        // recording rationale.
        executor.set_primary_identity(primary.rmw, primary.locator);
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        executor.install_wake_signal_on_primary();

        for spec in specs.iter().skip(1) {
            let session = nros_rmw_cffi::CffiRmw::open_with_rmw(spec.rmw, &spec.to_rmw_config())
                .map_err(NodeError::Transport)?;
            executor
                .extra_sessions
                .push(session)
                .map_err(|_| NodeError::NodeTableFull)?;
            // Issue 0436 — record WHICH backend/locator this extra is, so
            // `NodeBuilder::rmw(name)` can find it instead of opening a second
            // session against the same (singleton) backend.
            {
                let mut rmw_s = heapless::String::<32>::new();
                let _ = rmw_s.push_str(spec.rmw);
                let mut loc_s = heapless::String::<128>::new();
                let _ = loc_s.push_str(spec.locator);
                let _ = executor.extra_session_ids.push((rmw_s, loc_s));
            }
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            {
                let idx = executor.extra_sessions.len() - 1;
                executor.install_wake_signal_on_extra(idx);
            }
        }

        Ok(executor)
    }

    /// Per-entry-sized [`open_with_rmw`](Self::open_with_rmw): carves `backing`
    /// for the executor's tables instead of leaking a default one.
    ///
    /// # Safety
    /// `backing`/`sizing` as in [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in).
    pub unsafe fn open_with_rmw_in(
        rmw_name: &str,
        config: &ExecutorConfig<'_>,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Result<Self, NodeError> {
        if !nros_rmw_cffi::backend_registered() {
            return Err(NodeError::Transport(TransportError::ConnectionFailed));
        }

        let session = super::session_props::with_session_properties(&[], |properties| {
            nros_rmw_cffi::CffiRmw::open_with_rmw(
                rmw_name,
                &nros_rmw::RmwConfig {
                    locator: config.locator,
                    mode: config.mode,
                    domain_id: config.domain_id,
                    node_name: config.node_name,
                    namespace: config.namespace,
                    properties,
                },
            )
        })
        .map_err(|_| NodeError::Transport(TransportError::ConnectionFailed))?;
        // SAFETY: forwarded from this fn's contract.
        let mut executor = unsafe { Self::from_session_in(session, backing, sizing) };
        {
            // `config.clock_us` overrides the constructor's platform default
            // (issue: assigning `None` here clobbered it and re-enabled the
            // credit-the-requested-timeout fallback).
            if let Some(clock) = config.clock_us {
                executor.clock_us_fn = Some(clock);
                executor.last_spin_end_us = Some(clock());
            }
            // issue 0671 — the SAME rule as `clock_us` directly above, which is
            // why that one is guarded: a config that does not SPECIFY an epoch
            // must not be read as "this target HAS no epoch". Assigning `None`
            // here clobbered the constructor's platform default
            // (`Some(default_epoch_us)`), and `ExecutorConfig::new` — the path
            // `nros::init_*` + `ctx.config()` takes — leaves `epoch_us: None`,
            // so EVERY hosted node built that way silently lost its wall clock.
            // With no epoch, `Node::subscription` never attaches the age cell
            // (it needs `(STAMP_OFFSET, epoch)` both `Some`), so a baked
            // `max_age_ms` contract becomes a silently-dead monitor — the exact
            // outcome RFC-0052 says must never happen. The rate monitor rides
            // the GUARDED `clock_us_fn` and kept working, which is why only the
            // age half went quiet.
            if let Some(epoch) = config.epoch_us {
                executor.epoch_us_fn = Some(epoch);
            }
        }
        executor.set_node_identity(config.node_name, config.namespace);
        // Phase 156 — record primary identity for the session-
        // cache hit path. See `Executor::open` for the rationale.
        executor.set_primary_identity(rmw_name, config.locator);
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        executor.install_wake_signal_on_primary();
        Ok(executor)
    }
}

/// Per-backend session declaration for
/// [`Executor::open_multi`]. Each spec names an RMW backend (must
/// match one a backend registered under via
/// `nros_rmw_cffi_register_named`, which its self-registration calls) and
/// the locator + domain id to open against it.
#[cfg(feature = "rmw-cffi")]
#[derive(Clone, Copy)]
pub struct SessionSpec<'cfg> {
    pub rmw: &'cfg str,
    pub locator: &'cfg str,
    pub domain_id: u32,
    pub node_name: &'cfg str,
    pub namespace: &'cfg str,
    /// The session's backend-specific properties (`RmwConfig::properties`):
    /// what its domain's RMW file lowers to.
    /// Empty: none — the image's baked table is the DEFAULT session's and is
    /// never given to a spec.
    pub properties: &'cfg [(&'cfg str, &'cfg str)],
}

#[cfg(feature = "rmw-cffi")]
impl<'cfg> SessionSpec<'cfg> {
    /// Minimal spec — just RMW name + locator. Domain id defaults to
    /// 0; node name and namespace are empty.
    pub const fn new(rmw: &'cfg str, locator: &'cfg str) -> Self {
        Self {
            rmw,
            locator,
            domain_id: 0,
            node_name: "",
            namespace: "",
            properties: &[],
        }
    }

    /// The session's backend-specific properties.
    pub const fn properties(mut self, properties: &'cfg [(&'cfg str, &'cfg str)]) -> Self {
        self.properties = properties;
        self
    }

    pub const fn domain_id(mut self, domain_id: u32) -> Self {
        self.domain_id = domain_id;
        self
    }

    pub const fn node_name(mut self, name: &'cfg str) -> Self {
        self.node_name = name;
        self
    }

    pub const fn namespace(mut self, ns: &'cfg str) -> Self {
        self.namespace = ns;
        self
    }

    fn to_rmw_config(self) -> nros_rmw::RmwConfig<'cfg> {
        nros_rmw::RmwConfig {
            locator: self.locator,
            mode: nros_rmw::SessionMode::Client,
            domain_id: self.domain_id,
            node_name: self.node_name,
            namespace: self.namespace,
            properties: self.properties,
        }
    }
}

// Phase 128.A.3 — selector for the single-backend resolution path.
//
// On hosted (`std`) builds, read `$NROS_RMW`; mirrors ROS 2's
// `RMW_IMPLEMENTATION`. Returns the name as a byte vector so the
// caller can pass it to `nros_rmw_cffi::resolve_backend` and (when
// `Some`) to `CffiRmw::open_with_rmw`.
//
// On `no_std` / bare-metal builds, environment variables are not
// available; resolution always falls through to the single-backend
// or ambiguous path. Embedded users with multiple backends use the
// bridge surface `Executor::open_multi` instead.
// phase-359 W10 / issue 0687 — the private reader that stood here is gone, and
// so is the shared one that briefly replaced it. `ExecutorConfig::rmw` carries
// the selection instead: `nros::rmw_selector` reads the variable ONCE, at the
// hosted edge, and every consumer takes the value.

// ============================================================================
// SessionStore — owned or borrowed session
// ============================================================================

/// Session storage: owned or borrowed via raw pointer.
///
/// The C API creates a session in `rclc_support_init()` before the
/// executor. `Borrowed` lets the executor use that session without owning it.
///
/// An owned session that is SHARED (the per-sched-task model:
/// [`Executor::session_handle`]) must not live inline in its owner. A pointer
/// into the owner is a child of the owner's reference, so the owner's next
/// `&mut self` write disables it and every borrower reads through a dead
/// pointer. So an owning executor's session is carved (`Ownership::Carved`): written into a slot
/// of the caller-supplied backing, reached through a raw pointer derived from
/// the backing, and the owner and its borrowers reach it as equals. `Owned`
/// (inline) is left only for an owner whose sizing carved no slot, and
/// [`Executor::session_handle`] refuses to share it.
// Phase-573 W3 put a shared owned session on the heap under `alloc`; W6
// (issue 2845) carves it from the backing in every build, and the heap store
// is gone (user ruling 2026-11-27).
//
// Two variants, not three: `Carved` and `Borrowed` are one `Shared` variant
// with its `Ownership` beside the pointer. Two pointer-carrying variants next
// to the inline session cost the enum a tag of its own, 8 bytes on every
// target measured (536 -> 544 on x86_64), and every `Executor` carries one
// store. One pointer variant keeps the inline session's niche as the tag, so
// the store is the session's size, as it was before the carve (#5929).
#[allow(clippy::large_enum_variant)]
pub(crate) enum SessionStore {
    /// Held inline: an owner whose sizing carved no slot. Never shared.
    Owned(session::ConcreteSession),
    /// Behind a raw pointer: this executor's own session, in its backing's
    /// slot (`Ownership::Carved`, written at open and dropped in place when
    /// the store drops), or another executor's (`Ownership::Borrowed`).
    Shared(*mut session::ConcreteSession, Ownership),
}

/// Whose session a [`SessionStore::Shared`] pointer reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ownership {
    /// This executor's own, in its backing's slot; it drops the session.
    Carved,
    /// Another executor's; this one never drops it.
    Borrowed,
}

impl SessionStore {
    /// The store for a session this executor owns: written into `slot` when
    /// its sizing carved one (`Ownership::Carved`), else held inline and never shared.
    ///
    /// # Safety
    /// `slot`, when `Some`, points at an uninitialised, suitably aligned
    /// `ConcreteSession` that lives as long as the executor and that nothing
    /// else reaches, and it was derived from a raw pointer (the backing's, or a
    /// raw field projection), never through a reference that a later
    /// reborrow of its container would be a sibling of.
    pub(crate) unsafe fn owned(
        session: session::ConcreteSession,
        slot: Option<core::ptr::NonNull<core::mem::MaybeUninit<session::ConcreteSession>>>,
    ) -> Self {
        match slot {
            Some(slot) => {
                let p = slot.as_ptr() as *mut session::ConcreteSession;
                // SAFETY: the caller's contract above.
                unsafe { p.write(session) };
                SessionStore::Shared(p, Ownership::Carved)
            }
            None => SessionStore::Owned(session),
        }
    }

    /// Whether this executor owns the session (closes it when it drops).
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn is_owned(&self) -> bool {
        !matches!(self, SessionStore::Shared(_, Ownership::Borrowed))
    }

    /// The session as a pointer another executor may share, or `None` for a
    /// session held inline (see the type's doc).
    fn shareable_ptr(&mut self) -> Option<*mut session::ConcreteSession> {
        match self {
            SessionStore::Shared(p, _) => Some(*p),
            SessionStore::Owned(_) => None,
        }
    }
}

impl Drop for SessionStore {
    fn drop(&mut self) {
        // Keyed on the variant, never on the sizing: a borrowing executor whose
        // backing happens to carry a slot never wrote it.
        if let SessionStore::Shared(p, Ownership::Carved) = *self {
            // SAFETY: `owned` wrote the session there and nothing else drops
            // it; borrowers outlive no owner (`session_handle`'s contract).
            unsafe { core::ptr::drop_in_place(p) };
        }
    }
}

impl core::ops::Deref for SessionStore {
    type Target = session::ConcreteSession;
    fn deref(&self) -> &session::ConcreteSession {
        match self {
            SessionStore::Owned(s) => s,
            // SAFETY: a carved slot lives until this store drops, and a
            // borrowed session outlives its borrower (`session_handle`).
            SessionStore::Shared(ptr, _) => unsafe { &**ptr },
        }
    }
}

impl core::ops::DerefMut for SessionStore {
    fn deref_mut(&mut self) -> &mut session::ConcreteSession {
        match self {
            SessionStore::Owned(s) => s,
            // SAFETY: as `deref`.
            SessionStore::Shared(ptr, _) => unsafe { &mut **ptr },
        }
    }
}

/// An opaque, `Send` handle to an [`Executor`]'s RMW session.
///
/// In the per-sched-task model the boot executor opens the one session and hands each
/// spawned sched task a handle (not a borrow) so the task opens its own
/// [`Executor`] over that *same* session across the RTOS task boundary. Wrapping
/// the `pub(crate)` session pointer lets board crates (`nros-board-linux`,
/// `nros-board-freertos`, …) name + move the handle without naming the session
/// type. Obtain via [`Executor::session_handle`]; consume via
/// [`Executor::open_with_session_handle`].
#[cfg(any(has_rmw, test))]
pub struct SessionHandle(*mut session::ConcreteSession);

// SAFETY: the per-sched-task model deliberately shares one session across RTOS tasks;
// concurrent access is serialized by the RMW backend's internal locks (the RTOS
// targets build zenoh-pico `Z_FEATURE_MULTI_THREAD=1` — RFC-0032 §5.0). The
// boot executor owns the session and outlives every sched task.
#[cfg(any(has_rmw, test))]
unsafe impl Send for SessionHandle {}

#[cfg(any(has_rmw, test))]
impl SessionHandle {
    /// Convert to an opaque `*mut c_void` for C/C++ FFI.
    ///
    /// The returned pointer encodes the session address and is valid as long as
    /// the owning executor lives. Reconstruct via [`Self::from_raw`].
    pub fn into_raw(self) -> *mut core::ffi::c_void {
        self.0 as *mut core::ffi::c_void
    }

    /// Reconstruct a `SessionHandle` from an opaque pointer
    /// returned by [`Self::into_raw`].
    ///
    /// # Safety
    /// `ptr` must be a pointer obtained from `into_raw()` on a `SessionHandle`
    /// whose underlying session is still live and owned by its original executor.
    pub unsafe fn from_raw(ptr: *mut core::ffi::c_void) -> Self {
        Self(ptr as *mut session::ConcreteSession)
    }
}

/// Phase 228.C — pure callback-group filter decision. `None` = wildcard (accept
/// every group); `Some` = accept only listed groups. Backs
/// [`Executor::group_active`]; split out so the logic is unit-testable without a
/// live session.
pub(crate) fn group_filter_accepts(
    active: Option<&[super::storage::ActiveGroup]>,
    node: u64,
    group: &str,
) -> bool {
    match active {
        None => true,
        Some(v) => v.iter().any(|(n, g)| *n == node && g.as_str() == group),
    }
}

/// Bytes the parameter store asks the platform heap for, in ONE allocation.
///
/// The size of THIS build's store, which folds every knob that
/// shapes it (`MAX_PARAMETERS`, which a contract's `params:` derives, and the
/// board's string/array capacities). No formula and no measured constant: the
/// compiler's own answer, so the number reported below cannot drift from the
/// allocation it describes.
#[cfg(all(feature = "param-store", feature = "alloc"))]
pub const PARAMETER_STORE_BYTES: usize = core::mem::size_of::<nros_params::ParameterStorage>();

/// Issue 1706 -- a TEST seam standing in for a platform heap that returns NULL
/// for the store's request, on the current thread only (tests run in
/// parallel). Not a test `#[global_allocator]`: `check-feature-contract`
/// clause (e) allows exactly one, `nros-platform`'s.
#[cfg(all(test, feature = "alloc", feature = "param-store"))]
pub(crate) struct RefuseParameterStore;

#[cfg(all(test, feature = "alloc", feature = "param-store"))]
std::thread_local! {
    static REFUSE_PARAMETER_STORE: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "alloc", feature = "param-store"))]
impl RefuseParameterStore {
    // Only `executor::tests` arms it, and that module is mock-session only.
    #[cfg(not(feature = "rmw-cffi"))]
    pub(crate) fn arm() -> Self {
        REFUSE_PARAMETER_STORE.with(|c| c.set(true));
        Self
    }

    fn armed() -> bool {
        REFUSE_PARAMETER_STORE.with(core::cell::Cell::get)
    }
}

#[cfg(all(test, feature = "alloc", feature = "param-store"))]
impl Drop for RefuseParameterStore {
    fn drop(&mut self) {
        REFUSE_PARAMETER_STORE.with(|c| c.set(false));
    }
}

/// Issue 2023 / 2493 — create `node`'s `/parameter_events` publisher,
/// `rcl_interfaces/msg/ParameterEvent`, announced under `node`.
///
/// The ONE creation site `check-infra-queryable-counts` holds
/// [`PARAM_EVENT_PUBLISHERS`](crate::parameter_services::PARAM_EVENT_PUBLISHERS)
/// to, per node (issue 2493: every node is a publisher, as stock). A node with a record goes through the node's own publisher path (its
/// session, QoS overrides and the declared-QoS check); an executor with no
/// registered node — a direct-API image whose parameter services the
/// reconcile serves under the executor's own identity — publishes under that
/// same identity on the primary session, so the events and the six services
/// name one node.
#[cfg(feature = "param-services")]
fn create_param_event_pub(
    exec: &mut Executor<'_>,
    node: super::node_record::NodeId,
    qos: QoSProfile,
) -> Result<session::RmwPublisher, NodeError> {
    type Event = nros_rcl_interfaces::msg::ParameterEvent;
    const TOPIC: &str = "/parameter_events";
    if exec.nodes.get(node.index()).is_some() {
        return exec.create_raw_publisher_handle_on(
            node,
            TOPIC,
            <Event as RosMessage>::TYPE_NAME,
            <Event as RosMessage>::TYPE_HASH,
            qos,
            super::node::ProfileOrigin::Runtime,
            true,
        );
    }
    let node_name = exec.node_name.clone();
    let namespace = exec.namespace.clone();
    let mut topic = TopicInfo::new(
        TOPIC,
        <Event as RosMessage>::TYPE_NAME,
        <Event as RosMessage>::TYPE_HASH,
    )
    .with_domain(exec.domain_id)
    .with_namespace(&namespace)
    // Issue 2956 -- published through `session::publish_on_demand`.
    .with_on_demand(true)
    .with_runtime_created(true);
    if !node_name.is_empty() {
        topic = topic.with_node_name(&node_name);
    }
    let session = &mut *exec.session;
    // Issue 2920 -- the runtime's own profile: fitted, never refused for a
    // policy the backend cannot carry.
    let supported = Session::supported_qos_policies(session);
    let qos = super::node::fit_runtime_qos(qos, supported, "publisher", TOPIC);
    super::node::validate_qos_or_report(&qos, supported, "publisher", TOPIC)?;
    session.create_publisher(&topic, qos).map_err(|e| {
        super::node::creation_refused(
            "publisher",
            topic.name,
            e,
            TransportError::PublisherCreationFailed,
        )
    })
}

/// phase-556 W13 -- create `node`'s `/rosout` writer:
/// `rcl_interfaces/msg/Log` on the absolute topic `/rosout`, announced under
/// the node (its session, QoS overrides and the declared-QoS check, through
/// the node publisher path), with [`crate::rosout::qos_bounded`] -- VOLATILE,
/// the documented divergence from upstream's TRANSIENT_LOCAL.
///
/// The ONE creation site `check-infra-queryable-counts` holds
/// [`ROSOUT_PUBLISHERS`](crate::rosout::ROSOUT_PUBLISHERS) to, per node.
#[cfg(feature = "rosout")]
fn create_rosout_pub(
    exec: &mut Executor<'_>,
    node: super::node_record::NodeId,
) -> Result<session::RmwPublisher, NodeError> {
    type Log = nros_rcl_interfaces::msg::Log;
    crate::rmw_type_registry::register_type::<Log>()?;
    exec.create_raw_publisher_handle_on(
        node,
        crate::rosout::TOPIC,
        <Log as RosMessage>::TYPE_NAME,
        <Log as RosMessage>::TYPE_HASH,
        crate::rosout::qos_bounded(),
        super::node::ProfileOrigin::Runtime,
        // Issue 2956 -- published through `session::publish_on_demand`.
        true,
    )
}

/// phase-556 W13 -- the `/rosout` writer a record from `logger` goes to: the
/// writer of the node whose logger it is, or of the node it is a child of
/// (`<node>.<child>`); otherwise the first node with a writer. `None` when no
/// node has one.
///
/// The fallback is also what a multi-executor image (spawned tiers) gets:
/// the queue is process-wide and whichever executor spins first drains it, so
/// a record from another executor's node is published under this executor's
/// first node. Its `Log.name` still names the logger that raised it.
// Issue 2956 -- test-only, so gated exactly as its only callers' module
// (`executor::tests`, which a `rmw-cffi` build compiles out).
#[cfg(all(test, feature = "rosout", feature = "alloc", not(feature = "rmw-cffi")))]
pub(crate) fn rosout_route<'a>(
    nodes: &'a [super::node_record::NodeRecord],
    logger: &str,
) -> Option<&'a session::RmwPublisher> {
    rosout_route_on(nodes, logger).map(|(p, _)| p)
}

/// [`rosout_route`] plus the session slot the writer's node is on, which
/// `session::publish_on_demand` publishes through (issue 2956).
#[cfg(feature = "rosout")]
fn rosout_route_on<'a>(
    nodes: &'a [super::node_record::NodeRecord],
    logger: &str,
) -> Option<(&'a session::RmwPublisher, u8)> {
    let mut first = None;
    for r in nodes {
        let Some(p) = r.rosout.publisher() else {
            continue;
        };
        if first.is_none() {
            first = Some((p, r.session_idx));
        }
        let name = r.name.as_str();
        if logger == name
            || (logger.len() > name.len()
                && logger.starts_with(name)
                && logger.as_bytes()[name.len()] == b'.')
        {
            return Some((p, r.session_idx));
        }
    }
    first
}

/// phase-556 W13 -- say, once per node, that its `/rosout` writer could not
/// be created. Cold: it formats.
#[cfg(feature = "rosout")]
#[cold]
#[inline(never)]
fn report_rosout_refused(node: &str, e: NodeError) {
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "/rosout could not be created for node {} ({:?}); its log records are not \
         published.",
        node,
        e
    );
}

/// Issue 2023 — say that `/parameter_events` could not be created for a node
/// whose parameter services did come up. Cold: it formats.
#[cfg(feature = "param-services")]
#[cold]
#[inline(never)]
fn report_parameter_events_refused(e: NodeError) {
    // issue 2023
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "/parameter_events could not be created ({:?}); the parameter services are up, \
         but no parameter change is published. A publisher slot the image did not size \
         for is the usual cause.",
        e
    );
}

/// Issue 1706 -- say, once, that the parameter store did not fit.
///
/// The RFC-0100 D11 shape, one layer up from Cyclone's boot check: the
/// failure is named where it is decided, with the number a reader needs to
/// size the heap, instead of surfacing as an anonymous halt in the allocator.
/// What it can name is the REQUEST; the heap's own report (Zephyr's `HEAP
/// EXHAUSTED` line, the board's `nros: heap peak` line) carries the capacity.
#[cfg(feature = "param-store")]
#[cold]
fn report_parameter_store_refused() {
    // Issue 1812 -- with no heap there was no allocation to refuse: the
    // backing carved no store, and that is the whole story.
    #[cfg(not(feature = "alloc"))]
    {
        let logger = nros_log::get_logger("nros");
        nros_log::log_error!(
            logger,
            "parameter store refused: this executor's backing carves none and the build has no heap"
        );
        // issue 1812
        nros_log::log_error!(
            logger,
            "every parameter declaration on this executor is refused"
        );
        // Issue 2777 -- the knob in the one spelling every report uses.
        nros_log::log_error!(logger, "{}", nros_params::STORE_SIZE_KNOB);
        nros_log::log_error!(logger, "{}", nros_params::STORE_SIZE_DERIVED);
    }
    #[cfg(feature = "alloc")]
    report_parameter_heap_store_refused();
}

/// The `alloc` half of [`report_parameter_store_refused`]: the heap refused
/// the store's one allocation (issue 1706).
#[cfg(all(feature = "param-store", feature = "alloc"))]
#[cold]
fn report_parameter_heap_store_refused() {
    let slots = nros_params::MAX_PARAMETERS;
    // THREE short lines, not one sentence: a log backend truncates a long
    // line (Zephyr's cut the first draft at its slot count), and the number
    // is the one part that must survive.
    let logger = nros_log::get_logger("nros");
    nros_log::log_error!(
        logger,
        "parameter store refused: needs {} bytes in one allocation ({} slots x {})",
        PARAMETER_STORE_BYTES,
        slots,
        PARAMETER_STORE_BYTES / if slots == 0 { 1 } else { slots }
    );
    // issue 1706
    nros_log::log_error!(
        logger,
        "every parameter declaration on this executor is refused"
    );
    // phase-382 W3' -- the remedy that takes the store OUT of the heap comes
    // first: a build that knows the image builds a store carves it from the
    // executor backing instead (`nros_params::IMPLIED_STORE_SLOTS`).
    // Issue 2777 -- the knob in the one spelling every report uses.
    nros_log::log_error!(logger, "{}", nros_params::STORE_SIZE_KNOB);
    nros_log::log_error!(logger, "{}", nros_params::STORE_SIZE_DERIVED);
}

/// `text` typed as `declared`'s type — phase-482 W5. `None` when it does not
/// parse as that type, or the type takes no override yet (arrays).
///
/// A `NotSet` declaration has no type to follow, so the text decides: `true` /
/// `false`, then an integer, then a double, then a string — the order rcl's
/// YAML reading gives an unquoted scalar.
#[cfg(all(feature = "param-store", feature = "alloc"))]
fn typed_param_override(
    text: &str,
    declared: &nros_params::ParameterValue,
) -> Option<nros_params::ParameterValue> {
    let mut value = nros_params::ParameterValue::NotSet;
    typed_param_override_into(text, declared, &mut value).then_some(value)
}

/// [`typed_param_override`], written into `out` IN PLACE — issue 2118.
/// `false`, with `out` untouched, where that returns `None`.
///
/// Returning the value cost every caller two: the `Option` the callee builds
/// and the binding the caller moves it into (17 KiB on Cortex-M3 for one
/// declaration). A caller that fills a slot it holds keeps one.
#[cfg(all(feature = "param-store", feature = "alloc"))]
fn typed_param_override_into(
    text: &str,
    declared: &nros_params::ParameterValue,
    out: &mut nros_params::ParameterValue,
) -> bool {
    match ParamOverride::typed(text, declared.param_type()) {
        Some(typed) => {
            typed.write(out);
            true
        }
        None => false,
    }
}

/// An argv override's text, typed by its declaration -- issue 2104: the
/// TYPE is decided first and the value built once. A chain of
/// `Option<ParameterValue>`s (`.map(..).or_else(..)`) is one ~8 KiB
/// temporary per link, in every caller this inlines into.
///
/// Issue 2968 -- deciding is separate from writing, and a string past the
/// store's bound is refused while deciding, so a refused override leaves the
/// value it would have replaced untouched. That is what lets an override be
/// applied to the declared default IN its store slot, with no second value.
#[cfg(all(feature = "param-store", feature = "alloc"))]
enum ParamOverride<'t> {
    Bool(bool),
    Integer(i64),
    Double(f64),
    String(&'t str),
}

#[cfg(all(feature = "param-store", feature = "alloc"))]
impl<'t> ParamOverride<'t> {
    /// `text` typed as `declared`. `None` when it does not parse as that
    /// type, does not fit the store's string bound, or the type takes no
    /// override yet (arrays). A `NotSet` declaration has no type to follow,
    /// so the text decides: `true` / `false`, then an integer, then a double,
    /// then a string -- the order rcl's YAML reading gives an unquoted scalar.
    fn typed(text: &'t str, declared: nros_params::ParameterType) -> Option<Self> {
        use nros_params::ParameterType as T;
        let boolean = |t: &str| match t {
            "true" | "True" | "TRUE" => Some(true),
            "false" | "False" | "FALSE" => Some(false),
            _ => None,
        };
        let string =
            |t: &'t str| (t.len() <= nros_params::MAX_STRING_VALUE_LEN).then_some(Self::String(t));
        match declared {
            T::Bool => boolean(text).map(Self::Bool),
            T::Integer => text.parse::<i64>().ok().map(Self::Integer),
            T::Double => text.parse::<f64>().ok().map(Self::Double),
            T::String => string(text),
            T::NotSet => {
                if let Some(b) = boolean(text) {
                    Some(Self::Bool(b))
                } else if let Ok(i) = text.parse::<i64>() {
                    Some(Self::Integer(i))
                } else if let Ok(d) = text.parse::<f64>() {
                    Some(Self::Double(d))
                } else {
                    string(text)
                }
            }
            _ => None,
        }
    }

    /// Write the typed override into `out`. Infallible: `typed` already
    /// refused a string the store cannot hold.
    fn write(self, out: &mut nros_params::ParameterValue) {
        use nros_params::ParameterValue as V;
        match self {
            Self::Bool(b) => *out = V::Bool(b),
            Self::Integer(i) => *out = V::Integer(i),
            Self::Double(d) => *out = V::Double(d),
            Self::String(t) => {
                let fits = out.assign_string(t);
                debug_assert!(fits, "ParamOverride::typed checked the string bound");
            }
        }
    }
}

#[cfg(test)]
mod group_filter_tests {
    use super::group_filter_accepts;
    use crate::executor::storage::{ActiveGroup, node_identity_hash};

    type Group = heapless::String<32>;

    fn entry(node: &str, ns: &str, g: &str) -> ActiveGroup {
        let mut s = Group::new();
        s.push_str(g).unwrap();
        (node_identity_hash(node, ns), s)
    }

    #[test]
    fn wildcard_accepts_all() {
        assert!(group_filter_accepts(
            None,
            node_identity_hash("n", "/"),
            "anything"
        ));
    }

    #[test]
    fn set_accepts_only_listed_groups() {
        let active = [entry("n", "/", "ctrl")];
        let n = node_identity_hash("n", "/");
        assert!(group_filter_accepts(Some(&active[..]), n, "ctrl"));
        assert!(!group_filter_accepts(Some(&active[..]), n, "telem"));
    }

    /// issue 1172 — the SAME group id on a DIFFERENT node is not this sched task's.
    ///
    /// This is the case the whole change exists for: two nodes may legitimately
    /// declare `ctrl`, pinned to different sched tasks, and the old filter — keyed on
    /// the group name alone — admitted both onto whichever sched task asked first.
    #[test]
    fn the_same_group_on_another_node_is_not_accepted() {
        let active = [entry("talker", "/", "ctrl")];
        assert!(group_filter_accepts(
            Some(&active[..]),
            node_identity_hash("talker", "/"),
            "ctrl"
        ));
        assert!(
            !group_filter_accepts(
                Some(&active[..]),
                node_identity_hash("listener", "/"),
                "ctrl"
            ),
            "another node's identically-named group must NOT be admitted"
        );
    }

    /// The namespace is part of the identity, not decoration: two nodes may
    /// share a bare name under different namespaces, which is legal in ROS.
    #[test]
    fn the_same_name_under_another_namespace_is_a_different_node() {
        let active = [entry("talker", "/left", "ctrl")];
        assert!(!group_filter_accepts(
            Some(&active[..]),
            node_identity_hash("talker", "/right"),
            "ctrl"
        ));
    }

    /// An empty namespace and `/` are the SAME node. Both ends normalise, and
    /// if only one did, a filter would never match what it named.
    #[test]
    fn an_empty_namespace_normalises_to_root() {
        assert_eq!(
            node_identity_hash("talker", ""),
            node_identity_hash("talker", "/")
        );
    }

    /// The separator is load-bearing: without it `("ab","c")` and `("a","bc")`
    /// would hash alike, and a node name may contain any namespace character.
    #[test]
    fn the_name_namespace_split_cannot_be_forged() {
        assert_ne!(
            node_identity_hash("ab", "/c"),
            node_identity_hash("a", "b/c")
        );
    }

    /// phase-409 — the wildcard and an EMPTY filter are different answers, and
    /// the carved table cannot tell them apart on its own (the old
    /// `Option<Vec>` could). `Executor::active_groups_filtering` is what keeps
    /// them apart; this pins the distinction at the decision itself.
    #[test]
    fn an_empty_filter_is_not_the_wildcard() {
        let empty: [ActiveGroup; 0] = [];
        let n = node_identity_hash("n", "/");
        assert!(!group_filter_accepts(Some(&empty[..]), n, "anything"));
        assert!(group_filter_accepts(None, n, "anything"));
    }
}

// ============================================================================
// Executor
// ============================================================================

/// Backend-agnostic executor that owns a session.
///
/// Provides `create_node()` for entity creation and `drive_io()` for polling.
///
/// # Callback Mode
///
/// The executor supports arena-based callback registration via the
/// `node_mut(id).subscription(t)` builder and
/// [`register_service()`](Self::register_service), with dispatch via
/// [`spin_once()`](Self::spin_once). No heap allocation is needed.
///
/// The sizes are set via `NROS_EXECUTOR_MAX_CBS` (default 4) and
/// `NROS_EXECUTOR_ARENA_BYTES` (default 4096) environment variables at build time.
///
/// Phase 124.B.2 — opaque context handed to the runtime wake
/// callback. Backends store the raw pointer + invoke the callback;
/// the callback decodes back to `&WakeCtx`.
///
/// `repr(align(64))`, or more past 64 callback slots (`entity_wake::WAKE_CTX_ALIGN`),
/// because an entity waker carries its slot in the low bits of a pointer to
/// this struct (phase-397 W2, `entity_wake`).
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
#[repr(align(64))]
pub(crate) struct WakeCtx {
    /// Zero-sized: raises the alignment past 64 when the slot capacity does.
    _slot_align: [super::entity_wake::WakeCtxAlign; 0],
    pub(crate) flag: portable_atomic_util::Arc<portable_atomic::AtomicBool>,
    /// The wake primitive. Phase 130.3 added it beside a `std::sync::Condvar`
    /// pair and noted that "a future migration to a single primitive flips one
    /// branch instead of two"; phase-359 W10 is that migration, and this is the
    /// one that survived.
    pub(crate) node_wake: Option<portable_atomic_util::Arc<super::node_wake::NodeWake>>,
    /// phase-397 W2 — one bit per entry slot an attributed arrival has marked
    /// since the executor last took the word. Set by an entity waker
    /// (`entity_wake`), never by the session-scoped callback, which cannot
    /// name an entry. W3 reads it instead of scanning.
    /// `usize` words, not `u64`: 32-bit targets without 64-bit atomics have
    /// no `AtomicU64`. As many words as name every callback slot
    /// (`entity_wake::SLOTS`), each written with one single-word atomic.
    pub(crate) ready: super::slot_mask::AtomicSlotMask,
    /// phase-509 P9b item 3 (RFC-0108 D7) -- the band workers' wake objects
    /// (`Executor::attach_band_worker`), a list of `'static` waiters that is
    /// only ever pushed to. An attributed arrival wakes the worker whose band
    /// holds its slot; an unattributed one wakes every worker.
    pub(crate) band_waiters: portable_atomic::AtomicPtr<super::scheduler::BandWaiter>,
}

#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
impl WakeCtx {
    pub(crate) fn new(
        flag: portable_atomic_util::Arc<portable_atomic::AtomicBool>,
        node_wake: Option<portable_atomic_util::Arc<super::node_wake::NodeWake>>,
    ) -> Self {
        Self {
            _slot_align: [],
            flag,
            node_wake,
            ready: super::slot_mask::AtomicSlotMask::new(),
            band_waiters: portable_atomic::AtomicPtr::new(core::ptr::null_mut()),
        }
    }

    /// phase-509 P9b item 3 -- the wake for an arrival nothing attributes:
    /// the executor's own worker, and every band worker, since any of them
    /// may own the slot it is for.
    pub(crate) fn signal(&self) {
        self.signal_own();
        let mut w = self.band_waiters.load(portable_atomic::Ordering::Acquire);
        while !w.is_null() {
            // SAFETY: only `'static` waiters are linked, never unlinked.
            let waiter = unsafe { &*w };
            waiter.signal();
            w = waiter.next.load(portable_atomic::Ordering::Acquire);
        }
    }

    /// The executor's own worker's wake: flag, then the primitive. Shared by
    /// the session callback and the entity waker so the two cannot drift.
    pub(crate) fn signal_own(&self) {
        // Phase 141.B.2 — capture T0 at cb entry. No-op when the
        // probe feature is off or no cycle reader is installed.
        #[cfg(feature = "wake-latency-probe")]
        super::wake_probe::on_wake();
        // Lock-free: the `flag` store is SeqCst and therefore happens-before any
        // subsequent acquire in the waiter, so a wake cannot be missed even though
        // nothing is held here.
        self.flag.store(true, core::sync::atomic::Ordering::SeqCst);
        // phase-359 W10 — ONE primitive. This used to signal both a
        // `std::sync::Condvar` and (since phase 130.3) the `NodeWake`, "so the cb
        // keeps working whichever wait primitive spin_once is using". `spin_once`
        // now has only one, so this has only one to signal.
        if let Some(nw) = self.node_wake.as_ref() {
            nw.signal();
        }
    }

    /// Issue 2696 -- [`signal`](Self::signal) from an interrupt handler: the
    /// flag, the executor's own wake object, and every band worker, each
    /// through its interrupt-safe signal. `true` when the executor's own wake
    /// object took the signal; `false` when there is none or its port refuses
    /// (the flag is still set, and seen at the next deadline). A band
    /// worker's `wake_from_isr` reports nothing back.
    pub(crate) fn signal_from_isr(&self) -> bool {
        self.flag.store(true, core::sync::atomic::Ordering::SeqCst);
        let woke = self
            .node_wake
            .as_ref()
            .is_some_and(|nw| nw.signal_from_isr());
        let mut w = self.band_waiters.load(portable_atomic::Ordering::Acquire);
        while !w.is_null() {
            // SAFETY: only `'static` waiters are linked, never unlinked.
            let waiter = unsafe { &*w };
            waiter.signal_from_isr();
            w = waiter.next.load(portable_atomic::Ordering::Acquire);
        }
        woke
    }

    /// phase-397 W2 — an attributed arrival on entry `slot`: its bit, then the
    /// wake. The bit is set FIRST, so a waiter that sees the flag sees the bit.
    pub(crate) fn mark_ready(&self, slot: usize) {
        self.ready.set(slot);
        // phase-509 P9b item 3 (RFC-0108 D7) -- only the worker whose band
        // holds the slot; the executor's own worker when no band does.
        let mut w = self.band_waiters.load(portable_atomic::Ordering::Acquire);
        while !w.is_null() {
            // SAFETY: only `'static` waiters are linked, never unlinked.
            let waiter = unsafe { &*w };
            if waiter.slots.test(slot) {
                waiter.signal();
                return;
            }
            w = waiter.next.load(portable_atomic::Ordering::Acquire);
        }
        self.signal_own();
    }

    /// [`mark_ready`](Self::mark_ready) from an interrupt handler: the bit,
    /// then the interrupt-safe wake of the worker whose band holds the slot,
    /// else the executor's own. `true` when the executor's own wake object
    /// took the signal; a band worker's `wake_from_isr` reports nothing back,
    /// so a slot in a band answers `true` once its waiter has been signalled.
    pub(crate) fn mark_ready_from_isr(&self, slot: usize) -> bool {
        self.ready.set(slot);
        let mut w = self.band_waiters.load(portable_atomic::Ordering::Acquire);
        while !w.is_null() {
            // SAFETY: only `'static` waiters are linked, never unlinked.
            let waiter = unsafe { &*w };
            if waiter.slots.test(slot) {
                waiter.signal_from_isr();
                return true;
            }
            w = waiter.next.load(portable_atomic::Ordering::Acquire);
        }
        self.flag.store(true, core::sync::atomic::Ordering::SeqCst);
        self.node_wake
            .as_ref()
            .is_some_and(|nw| nw.signal_from_isr())
    }
}

/// Phase 124.B.2 — runtime wake callback.
///
/// RT-context contract:
///
/// * **Thread-safe**: callable from any thread. The cb is lock-free
///   — it sets `wake_flag` and signals the executor's `NodeWake`, a
///   binary semaphore, which holds a signal sent before the waiter
///   blocks, so no wakeup is lost. (A condvar pair guarded it before
///   phase-359 W10: the waiter checked `wake_flag` under ~~`wake_mu`~~.)
/// * **NOT async-signal-safe on POSIX**: `pthread_cond_signal`
///   isn't on the POSIX async-signal-safe function list. For POSIX
///   signal handler wake, use a `signalfd` + select pattern in a
///   thread that owns the wake duty — that pattern is Linux-only
///   (`signalfd`/`eventfd` are Linux syscalls, not POSIX), which is
///   why the `WakeSignalFd` worker is gated `target_os = "linux"`.
/// * **NOT for an interrupt handler.** It reaches the port's thread signal
///   (`xSemaphoreGive` on FreeRTOS, which must not run in an ISR). An
///   interrupt calls [`nros_rmw_runtime_wake_cb_from_isr`] instead, which
///   [`GuardCondition::trigger_from_isr`](super::GuardCondition::trigger_from_isr)
///   reaches (issue 2696).
/// * **Bounded execution time**: O(1) — atomic store + cv notify.
///   No allocation, no contended lock.
///
/// The cb is the symbol backends invoke from their async wake path
/// (datagram arrival, worker-thread enqueue, etc.). It does
/// flag-write + condvar-signal in that order, lock-free.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
pub(crate) unsafe extern "C" fn nros_rmw_runtime_wake_cb(ctx: *mut core::ffi::c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: ctx points at a `WakeCtx` owned by an Executor still
    // alive at the time of the call. `Executor::clear_wake_signal`
    // discharges that obligation — `set_wake_callback(None, _)` on the
    // primary and every extra session — from `Executor::close` (before
    // the session closes) and from the end of `Executor::drop` (before
    // `wake_ctx` is dropped). Issue 1385: until then this comment named
    // an "`install_wake_*` teardown path" that did not exist, and
    // `set_wake_callback(None` occurred nowhere in the tree but here.
    let wake = unsafe { &*(ctx as *const WakeCtx) };
    wake.signal();
}

/// phase-436 — the callback a backend holds when several executors share its
/// session: signal every member of the [`WakeFanout`](super::wake_fanout)
/// whose address is `ctx`. The entry is a `static`, so `ctx` never dangles.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
pub(crate) unsafe extern "C" fn nros_rmw_fanout_wake_cb(ctx: *mut core::ffi::c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: `ctx` is `WakeFanout::as_ctx` of a `static` pool entry.
    let fanout = unsafe { &*(ctx as *const super::wake_fanout::WakeFanout) };
    fanout.fire(nros_rmw_runtime_wake_cb);
}

/// phase-467 Row 8 — the symbol a backend invokes when the ROS GRAPH changes.
///
/// `rmw_event_callback_t`'s shape, so it fits the ABI slot unchanged:
/// `user_data` plus a coalesced count, and no payload. The count is IGNORED on
/// purpose — a guard condition is a level, not a queue, so N changes observed
/// before the executor spins are one dispatch. That is the same collapse
/// `guard_try_process` already performs on a flag several `trigger()`s set.
///
/// RT-context contract: identical to [`nros_rmw_runtime_wake_cb`] and for the
/// same reason — a relaxed-store-plus-wake, O(1), no allocation, no lock. Both
/// are called from a transport or worker thread.
///
/// # Safety
///
/// `user_data` must be the pointer `Executor::install_graph_change_guard`
/// passed: a `GuardCondition` in a box that executor owns. The obligation is
/// discharged by `clear_graph_change_signal`, which retires the pointer from
/// the backend BEFORE the box is freed, from `close()` and from `drop`. Issue
/// 1385 is what the other ordering costs.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
pub(crate) unsafe extern "C" fn nros_rmw_runtime_graph_change_cb(
    user_data: *const core::ffi::c_void,
    _count: usize,
) {
    if user_data.is_null() {
        return;
    }
    // SAFETY: see this function's `# Safety`.
    let guard = unsafe { &*(user_data as *const GuardCondition) };
    guard.trigger();
}

/// Linux signalfd worker.
///
/// Owns a Linux `eventfd` plus a worker task that `read()`s the
/// fd and forwards it as a wake. The eventfd
/// write side is async-signal-safe per the kernel contract
/// (`write(2)` to an eventfd is permitted from signal handlers),
/// closing the gap that `pthread_cond_signal` leaves open on POSIX.
///
/// Lifecycle:
///   * Constructed lazily in `Executor::signal_fd()` on first
///     caller request.
///   * `Drop` writes a shutdown sentinel + joins the worker.
///
/// Caller flow (signal handler):
///   1. Get fd via `Executor::signal_fd()` before installing the
///      handler.
///   2. Handler does `eventfd_write(fd, 1)` (equivalently,
///      `write(fd, &1u64, 8)`).
///   3. Worker thread reads the fd, signals wake_cv. spin_once
///      blocked in cv.wait_timeout_while sees flag=true and exits.
///
/// The worker is a PLATFORM TASK, not a `std::thread`, and it
/// forwards through the same [`NodeWake`](super::node_wake::NodeWake) the
/// runtime wake callback uses rather than a `std::sync::Condvar`. The eventfd
/// itself is still Linux — that is what makes the write async-signal-safe — so
/// this stays `target_os = "linux"`; what it no longer is, is std-only.
#[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
pub struct WakeSignalFd {
    fd: core::ffi::c_int,
    ctx: portable_atomic_util::Arc<SignalFdCtx>,
    task: Option<nros_platform_api::task::PlatformTask>,
}

/// What the signalfd worker task needs, reachable through one pointer.
#[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
struct SignalFdCtx {
    fd: core::ffi::c_int,
    shutdown: portable_atomic::AtomicBool,
    /// The executor's wake state — the same `WakeCtx` the runtime callback
    /// decodes, reached as an address so the context is plainly `Send`.
    wake_ctx: usize,
}

/// Worker entry: read the eventfd, forward as a wake, until shut down.
///
/// # Safety
/// `arg` must point at a live [`SignalFdCtx`] whose `wake_ctx` addresses a
/// `WakeCtx` that outlives this task.
#[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
unsafe extern "C" fn signal_fd_worker(arg: *mut core::ffi::c_void) -> *mut core::ffi::c_void {
    // SAFETY: the spawn site passes `Arc::as_ptr` of a ctx it keeps alive until
    // after the join in `Drop`.
    let ctx = unsafe { &*(arg as *const SignalFdCtx) };
    loop {
        let mut buf = [0u8; 8];
        // SAFETY: reading 8 bytes from an eventfd into an 8-byte buffer.
        let n = unsafe { libc::read(ctx.fd, buf.as_mut_ptr() as *mut core::ffi::c_void, 8) };
        if ctx.shutdown.load(portable_atomic::Ordering::Acquire) {
            return core::ptr::null_mut();
        }
        if n <= 0 {
            // EINTR / EOF — shutdown was re-checked above, so loop.
            continue;
        }
        // Same effect as `nros_rmw_runtime_wake_cb`, reached directly because
        // the shutdown check above plus `Drop`'s join is what guarantees the
        // `WakeCtx` is still alive.
        // SAFETY: `wake_ctx` addresses the executor's `WakeCtx`, which outlives
        // this task by that same guarantee.
        unsafe {
            let w = &*(ctx.wake_ctx as *const WakeCtx);
            w.flag.store(true, portable_atomic::Ordering::SeqCst);
            if let Some(wake) = w.node_wake.as_ref() {
                wake.signal();
            }
        }
    }
}

#[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
impl WakeSignalFd {
    /// Spawn the worker. `wake_ctx_ptr` is the `*const WakeCtx`
    /// produced by `Executor::wake_ctx_ptr` — same value the
    /// runtime wake cb decodes.
    ///
    /// phase-359 W10 — returns `NodeError` rather than `std::io::Error`. The
    /// only caller is `Executor::signal_fd`, and the errno detail it used to
    /// carry had no consumer: the one failure a caller can act on is "this
    /// platform would not give me the worker", which is what
    /// `NotInitialized` says — the eventfd and the task are both subsystems
    /// this capability requires and neither is guaranteed.
    fn new(wake_ctx_ptr: *const WakeCtx) -> Result<Self, NodeError> {
        // SAFETY: `eventfd(2)` with a valid flag; returns -1 on failure.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(NodeError::NotInitialized);
        }
        let ctx = portable_atomic_util::Arc::new(SignalFdCtx {
            fd,
            shutdown: portable_atomic::AtomicBool::new(false),
            wake_ctx: wake_ctx_ptr as usize,
        });
        let arg = portable_atomic_util::Arc::as_ptr(&ctx) as *mut core::ffi::c_void;
        // SAFETY: `arg` points at a ctx this struct owns and keeps alive until
        // after the join in `Drop`.
        let Some(task) = (unsafe {
            nros_platform_api::task::PlatformTask::spawn(
                signal_fd_worker,
                arg,
                // A read(2) loop and one atomic store — the smallest stack any
                // port will honour is plenty.
                8192,
                c"nros-wakefd".as_ptr(),
            )
        }) else {
            // SAFETY: nothing else holds the fd — the task never started.
            unsafe { libc::close(fd) };
            return Err(NodeError::NotInitialized);
        };
        Ok(Self {
            fd,
            ctx,
            task: Some(task),
        })
    }

    /// Returns the writable eventfd. The caller (typically a POSIX
    /// signal handler) writes any non-zero 8-byte value to trigger
    /// a wake. `write(2)` on an eventfd is async-signal-safe per
    /// `eventfd(2)` man page.
    pub fn fd(&self) -> core::ffi::c_int {
        self.fd
    }
}

#[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
impl Drop for WakeSignalFd {
    fn drop(&mut self) {
        self.ctx
            .shutdown
            .store(true, portable_atomic::Ordering::Release);
        // Wake the worker so it re-checks shutdown: it is blocked in `read`,
        // which only this write can release.
        let one: u64 = 1;
        // SAFETY: an 8-byte write to our own eventfd.
        unsafe {
            libc::write(self.fd, &one as *const u64 as *const core::ffi::c_void, 8);
        }
        if let Some(task) = self.task.take() {
            task.join();
        }
        // SAFETY: the worker has exited, so nothing else touches the fd.
        unsafe { libc::close(self.fd) };
    }
}

/// Issue 2696 -- [`nros_rmw_runtime_wake_cb`] from an interrupt handler, or
/// on POSIX from a signal handler: what
/// [`GuardCondition::trigger_from_isr`](super::GuardCondition::trigger_from_isr)
/// calls. It sets the flag and signals through each port's
/// `nros_platform_wake_signal_from_isr` and each band worker's
/// `wake_from_isr`, never the thread signal (`xSemaphoreGive` on FreeRTOS
/// corrupts the scheduler from an interrupt). No allocation, no lock.
///
/// `ctx` semantics identical to [`nros_rmw_runtime_wake_cb`].
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
pub(crate) unsafe extern "C" fn nros_rmw_runtime_wake_cb_from_isr(
    ctx: *mut core::ffi::c_void,
) -> bool {
    if ctx.is_null() {
        return false;
    }
    // SAFETY: as `nros_rmw_runtime_wake_cb`.
    let wake = unsafe { &*(ctx as *const WakeCtx) };
    wake.signal_from_isr()
}

/// Executor-owned component tick slot.
///
/// The layering-clean half of the `install` seam's tick fix.
/// A `nros`-layer `install`/`register_node_borrowed`
/// builds an `Arc<ComponentCell>` (the typed/poll-driven component
/// state) and enrolls it here via [`Executor::enroll_component`]; the
/// executor then drives `tick` on every enrolled slot at the tail of
/// each [`spin_once`](Executor::spin_once) — so `install`'d nodes
/// (C, C++, **and Rust owned-spin**) tick, closing the
/// service-client/action poll gap that the callback-`Arc`-only
/// lifetime left open.
///
/// The executor only sees raw pointers + `extern "C"` fn pointers (no
/// `nros` dep — `nros-node` is the lower layer):
///
/// * `state` — a *leaked* `Arc<ComponentCell>` (via `Arc::into_raw`),
///   re-borrowed by the `nros`-side `tick`/`drop` fns. Unlike a
///   pub/sub/timer component (kept alive by the executor's per-entity
///   callback `Arc` clones), a poll-only component has no callbacks, so
///   the slot must own a clone of the cell — hence the paired `drop`.
/// * `tick` — `nros`-side `extern "C"` fn that casts `state` back to
///   `&ComponentCell`, casts `exec_ctx` back to `*mut Executor`, and
///   runs that one cell's tick (mirrors `ExecutorNodeRuntime::run_ticks`).
/// * `drop` — `nros`-side `extern "C"` fn run on `Executor::drop` that
///   reconstitutes + drops the leaked `Arc`, so the executor owns the
///   cell's lifetime.
#[derive(Clone, Copy)]
pub struct ComponentSlot {
    /// Leaked `Arc<ComponentCell>` (opaque to the executor). Owned by
    /// this slot — dropped via `drop` on `Executor::drop`.
    pub state: *mut core::ffi::c_void,
    /// `nros`-side tick trampoline: `(state, exec_ctx)` where `exec_ctx`
    /// is `*mut Executor`. Drives one component's `tick`.
    pub tick: unsafe extern "C" fn(state: *mut core::ffi::c_void, exec_ctx: *mut core::ffi::c_void),
    /// `nros`-side drop trampoline: reconstitutes + drops the leaked
    /// `Arc<ComponentCell>` at `state`. Run once on `Executor::drop`.
    pub drop: unsafe extern "C" fn(state: *mut core::ffi::c_void),
    /// The level that registered the component
    /// (`Executor::set_registering_level` at enrol time), whose pass runs its
    /// `tick`; `NO_OWNING_LEVEL` on an executor whose levels do not own
    /// their slots, where the executor's own worker ticks every component.
    pub level: u8,
    /// Whether the component's `tick` does any work. A tick
    /// runs once per spin and is how a component polls a service reply or
    /// completes an action goal, so an executor holding one keeps the spin
    /// cadence ([`Executor::entry_spin_budget`]). `false` only for a
    /// component that states it has no tick.
    pub ticks: bool,
}

// SAFETY: two raw pointers + two extern "C" fn pointers. The `state` pointer's Send/Sync matches the owning
// `Executor` (`unsafe impl Send for Executor`); the fn pointers are
// Send/Sync by definition.
unsafe impl Send for ComponentSlot {}
unsafe impl Sync for ComponentSlot {}

/// phase-271 — fixed capacity of the per-spin ready-sets (FIFO bitmap + EDF
/// heap) and the dispatch loop's upper bound. The executor's callback index is
/// carried in slot masks (`slot_mask::SlotMask`), so a callback table holds at
/// most this many entries regardless of per-entry sizing; the ready-sets are
/// sized to this ceiling (stack-transient) so any entry slice up to it
/// dispatches correctly.
///
/// The value is `crate::config::CALLBACK_SLOT_CAPACITY`, derived from the
/// image's own callback counts; the carve caps every table at it
/// (`storage::callback_slots`).
pub(crate) const MAX_CALLBACK_SLOTS: usize = crate::config::CALLBACK_SLOT_CAPACITY;

/// Whether a
/// slot whose backend cannot attribute an arrival (XRCE, uORB) is probed after
/// every callback ([`Executor::set_reprobe_each_callback`]) or once per pass.
///
/// Measured on the host (`reprobe_cost_on_an_unattributed_executor`, release
/// build, x86-64, `NROS_EXECUTOR_MAX_CBS=32`): 32 unattributed subscriptions,
/// 4 ready per pass, empty callbacks. Once per pass 380-385 ns per pass;
/// after every callback 565-577 ns, i.e. +185-191 ns per pass, +46-48 ns per
/// callback, 1.65-1.71 ns per extra `has_data` (a mock's: no FFI, no
/// transport). The cost is one probe per unsettled slot per CALLBACK, so it
/// grows with slots x callbacks, and a real XRCE or uORB probe crosses the
/// rmw C ABI on an MCU several times slower than this host. Decided: once
/// per pass by default (an XRCE / uORB image keeps today's probe cost), with
/// the per-callback probe an opt-in. Pushed readiness (zenoh, which
/// attributes every arrival) joins mid-pass whatever this says, for one
/// atomic swap per callback.
pub const REPROBE_EACH_CALLBACK_DEFAULT: bool = false;

/// Issue 1667 — the arena's allocation grain. Every region the arena hands out
/// starts on it and is a multiple of it, so a released region is always big
/// enough, and aligned enough, to hold its own free-list node.
pub(crate) const ARENA_GRAIN: usize = core::mem::align_of::<u64>();

/// Issue 1667 — the smallest region the arena hands out: one free-list node
/// (`next`, `len`), rounded to the grain.
pub(crate) const ARENA_MIN_REGION: usize =
    (2 * core::mem::size_of::<usize>()).next_multiple_of(ARENA_GRAIN);

/// Issue 1667 — the end of the free list.
const ARENA_FREE_NONE: usize = usize::MAX;

/// Issue 1496 — one arena region, as an allocation hands it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FreedRegion {
    pub(crate) offset: usize,
    pub(crate) len: usize,
}

/// The slots of one executor's RAM remap table
/// (across all its nodes).
///
/// The launch file's rules no longer live
/// here: they are one `const` table in flash every executor reads
/// ([`super::launch_remap`]). This table holds the RUNTIME rules: `--ros-args
/// -r` rules (`crate::ros_args::install_argv_remaps`) and rules a hand-written
/// caller declares with [`Executor::declare_remap`]. Its default is
/// [`crate::config::RUNTIME_REMAPS`]: 16 on a target with process arguments,
/// 0 on bare metal (no argv; `NROS_EXECUTOR_RUNTIME_REMAPS` restores slots).
pub const MAX_REMAPS: usize = crate::config::RUNTIME_REMAPS;

/// Why [`Executor::declare_remap`] refused a rule -- never a silently dropped
/// routing rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemapRefused {
    /// This executor has no runtime remap table: bare metal sizes it 0, since
    /// the launch's rules are the flash table and there is no argv. Restore
    /// slots with `NROS_EXECUTOR_RUNTIME_REMAPS`, or let codegen emit the rule
    /// into the launch table.
    NoRuntimeTable,
    /// The runtime table is full (`ExecutorSizing::remaps` slots, shared with
    /// `--ros-args -r` rules).
    TableFull,
    /// A string is longer than its slot (node name / namespace 64 bytes,
    /// `from` / `to` `MAX_RESOLVED_NAME_LEN`).
    TooLong,
}

impl core::fmt::Display for RemapRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoRuntimeTable => f.write_str(
                "declare_remap: this executor has no runtime remap table (0 slots: bare \
                 metal takes launch remaps from the flash table, nros_cpp_set_launch_remaps); \
                 set NROS_EXECUTOR_RUNTIME_REMAPS to restore runtime slots",
            ),
            Self::TableFull => f.write_str(
                "declare_remap: the runtime remap table is full (NROS_EXECUTOR_RUNTIME_REMAPS \
                 slots, shared with --ros-args -r rules)",
            ),
            Self::TooLong => f.write_str(
                "declare_remap: a name is longer than its slot (node name and namespace 64 \
                 bytes, from/to MAX_RESOLVED_NAME_LEN)",
            ),
        }
    }
}

/// Which of [`crate::names::resolve_name_layered`]'s two tiers a stored rule
/// belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemapTier {
    /// Projected from the launch file (`declare_remap`, which the generated
    /// entry calls). AUTHORITATIVE, scoped to one `(name, namespace)`.
    Launch,
    /// Parsed from `--ros-args` (`crate::ros_args::install_argv_remaps`).
    /// FALLBACK — consulted only when no launch rule matched. Scoped to every
    /// node, or to the nodes of one NAME (rcl matches a `node:` prefix
    /// against the name alone).
    Argv,
}

/// Phase 305 W3 (issue 0255) — one remap rule. `from`/`to` are stored RAW (as
/// written); the lookup in [`Executor::resolve_entity_name_for`] expands both
/// sides against the owning node's identity via `crate::names` (exact-FQN
/// match, no wildcards).
///
/// The table holds BOTH tiers, so each rule records which one it belongs to.
/// The tier is still decided at resolution, by
/// [`crate::names::resolve_name_layered`]'s two parameters, never by where a
/// rule sits in this table — `tier_rules` splits the table into those two
/// arguments. That is what keeps declaration order from deciding between the
/// channels: an argv rule installed before a launch rule still loses to it.
pub(crate) struct RemapRule {
    /// For [`RemapTier::Launch`]: the owning node. For [`RemapTier::Argv`]:
    /// the node name a `name:from:=to` rule was restricted to, or EMPTY for a
    /// rule that applies to every node.
    pub(crate) node_name: heapless::String<64>,
    /// For [`RemapTier::Launch`] only (normalised, `/` for root). Unused by
    /// argv rules, whose node prefix carries no namespace.
    pub(crate) namespace: heapless::String<64>,
    pub(crate) from: heapless::String<{ crate::names::MAX_RESOLVED_NAME_LEN }>,
    pub(crate) to: heapless::String<{ crate::names::MAX_RESOLVED_NAME_LEN }>,
    pub(crate) tier: RemapTier,
}

impl RemapRule {
    /// Does this rule belong to `tier` and apply to the node `(node_name, ns)`?
    /// `ns` must already be normalised (`/` for root).
    fn applies(&self, tier: RemapTier, node_name: &str, ns: &str) -> bool {
        self.tier == tier
            && match tier {
                // Issue 2739 -- a launch rule is keyed by the identity the
                // launch file STATED. When the environment rung replaced a part
                // of the node's identity, the rule's value for that part is the
                // stated one, so that part is not compared: the name is
                // replaced only in a one-node image (every launch rule is that
                // node's), the namespace for every node.
                RemapTier::Launch => {
                    (super::env_identity::renames_node() || self.node_name.as_str() == node_name)
                        && (super::env_identity::replaces_namespace()
                            || self.namespace.as_str() == ns)
                }
                RemapTier::Argv => {
                    self.node_name.is_empty() || self.node_name.as_str() == node_name
                }
            }
    }
}

/// The rules of one tier that apply to one node, in declaration order, as the
/// `(from, to)` pairs [`crate::names::resolve_name_layered`] takes. The ONE
/// place a stored table is split into the two tiers — the executor's resolver,
/// `NodeHandle`, and the Rust component road (through
/// `crate::ros_args::argv_fallback`) all read through it.
pub(crate) fn tier_rules<'r>(
    table: &'r [Option<RemapRule>],
    tier: RemapTier,
    node_name: &'r str,
    namespace: &'r str,
) -> impl Iterator<Item = (&'r str, &'r str)> + 'r {
    let ns = nros_rmw::canonical_namespace(namespace);
    table
        .iter()
        .flatten()
        .filter(move |r| r.applies(tier, node_name, ns))
        .map(|r| (r.from.as_str(), r.to.as_str()))
}

/// Issue 1971 -- the two places an executor's remap rules live, read as the
/// two tiers of [`crate::names::resolve_name_layered`]:
///
/// * AUTHORITATIVE: the launch table in flash (`launch`) and, after it, any
///   rule a hand-written caller declared at run time (`RemapTier::Launch`
///   rows of `runtime`);
/// * FALLBACK: the `--ros-args -r` rules (`RemapTier::Argv` rows of
///   `runtime`).
///
/// The tier is decided by which parameter a rule is passed in, never by
/// where it sits, so an argv rule installed before a launch rule still loses.
#[derive(Clone, Copy)]
pub(crate) struct RemapView<'r> {
    pub(crate) launch: &'r [super::launch_remap::LaunchRemap],
    pub(crate) runtime: &'r [Option<RemapRule>],
}

impl<'r> RemapView<'r> {
    /// The authoritative rules for one node: the flash table's, then the
    /// runtime-declared ones.
    pub(crate) fn launch_rules<'a>(
        self,
        node_name: &'a str,
        ns: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + 'a
    where
        'r: 'a,
    {
        super::launch_remap::launch_rules_for(self.launch, node_name, ns).chain(tier_rules(
            self.runtime,
            RemapTier::Launch,
            node_name,
            ns,
        ))
    }

    /// The fallback (`--ros-args -r`) rules for one node.
    pub(crate) fn argv_rules<'a>(
        self,
        node_name: &'a str,
        ns: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + 'a
    where
        'r: 'a,
    {
        tier_rules(self.runtime, RemapTier::Argv, node_name, ns)
    }

    /// `resolve_name_layered` over both tiers.
    pub(crate) fn resolve(
        self,
        source: &str,
        node_name: &str,
        ns: &str,
    ) -> Result<crate::names::ResolvedName, ()> {
        crate::names::resolve_name_layered(
            source,
            node_name,
            ns,
            self.launch_rules(node_name, ns),
            self.argv_rules(node_name, ns),
        )
    }
}

/// The executor's halt flag, in the one shape each configuration can hold.
///
/// Issue 1177. With an allocator it is refcounted, because `halt_flag()` hands
/// a caller its own handle to set from a signal handler or another thread.
/// Without one there is no handle to hand out -- a C caller reaches the
/// executor through its own pointer and calls `cancel()` directly -- so a plain
/// atomic is the whole requirement.
///
/// `Arc<AtomicBool>` derefs to `AtomicBool`, so every `load`/`store` below is
/// written once and only construction and the getter are cfg'd.
#[cfg(feature = "alloc")]
pub(crate) type HaltFlag = portable_atomic_util::Arc<portable_atomic::AtomicBool>;
/// See [`HaltFlag`] above -- the no-allocator shape.
#[cfg(not(feature = "alloc"))]
pub(crate) type HaltFlag = portable_atomic::AtomicBool;

/// The executor's entry arena, held as a raw pointer and a length rather than
/// a `&'s mut [MaybeUninit<u8>]` (RFC-0108 D9, issue 2675).
///
/// Every path into the arena derives its pointer from this one: the pass that
/// dispatches an entry, and a callback that calls back into the executor (a C
/// timer cancel writes the entry it is running from). A stored `&mut` would
/// give each path its own reborrow, and a write through one disables the
/// other, so the pass could not touch the entry again after the callback.
/// Raw pointers derived from one raw pointer share its permission, so the
/// pass and the callback stay compatible, and each entry's own `&mut` is
/// derived afresh after the callback returns.
pub(crate) struct ArenaRef<'s> {
    ptr: core::ptr::NonNull<MaybeUninit<u8>>,
    len: usize,
    _borrow: core::marker::PhantomData<&'s mut [MaybeUninit<u8>]>,
}

impl<'s> ArenaRef<'s> {
    /// Hold `arena` for `'s`: the executor is its only user from here on.
    pub(crate) fn new(arena: &'s mut [MaybeUninit<u8>]) -> Self {
        let len = arena.len();
        Self {
            ptr: core::ptr::NonNull::from(arena).cast(),
            len,
            _borrow: core::marker::PhantomData,
        }
    }

    /// The arena's first byte, for a write.
    #[inline]
    pub(crate) fn as_mut_ptr(&self) -> *mut MaybeUninit<u8> {
        self.ptr.as_ptr()
    }

    /// The arena's first byte, for a read.
    #[inline]
    pub(crate) fn as_ptr(&self) -> *const MaybeUninit<u8> {
        self.ptr.as_ptr()
    }

    /// The arena's size in bytes.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

// SAFETY: `ArenaRef` stands for the `&'s mut [MaybeUninit<u8>]` it was made
// from, which is `Send` and `Sync` (bytes); it adds no shared state.
unsafe impl Send for ArenaRef<'_> {}
// SAFETY: as above.
unsafe impl Sync for ArenaRef<'_> {}

// RFC-0128 D8 (phase-554 W3 slice B).
/// The open of an executor-level entity
/// that belongs to the image's primary node, run by
/// [`Executor::open_on_primary_node`]: with `ctx` and `arg` as installed, and
/// the executor, whose primary node now exists (or, in a zero-node image, at
/// the first spin -- see [`Executor::open_pending_on_configured_name`]).
///
/// # Safety
/// The installer guarantees `ctx` is valid for the call.
pub type PrimaryNodeHook = unsafe fn(
    ctx: *mut core::ffi::c_void,
    arg: u32,
    executor: &mut Executor<'_>,
) -> Result<(), NodeError>;

pub struct Executor<'s> {
    /// Issue 0656 — the ROS domain this executor's entities belong to.
    ///
    /// Retained because it was NOT: `open_in` passed `config.domain_id` into
    /// `RmwConfig` and dropped it, so every entity built from the executor
    /// (rather than from a `Node`, which keeps its own) declared on domain 0
    /// whatever `ROS_DOMAIN_ID` said. The value was read, printed, and then not
    /// used where it counts — issue 0161's shape.
    pub(crate) domain_id: u32,
    pub(crate) session: SessionStore,
    /// phase-271 (issue 0110) — the six sized tables are no longer inline
    /// arrays baked to `nros-node`'s build-time consts; they borrow
    /// caller-owned, per-entry-sized storage (`&'s mut` slices carved from a
    /// raw `[MaybeUninit<u64>]` backing by [`super::storage::carve`]). Lets a
    /// fat native entry and a lean embedded entry in one shared-target
    /// workspace each size to its own topology. `Executor` stays non-generic
    /// (lifetime only) so the C/C++ FFI keeps wrapping one concrete type.
    pub(crate) arena: ArenaRef<'s>,
    pub(crate) arena_used: usize,
    /// Issue 1496 / 1667 — the head of the FREE LIST: arena regions given back
    /// by a released entry, reused first-fit by the next allocation that fits.
    ///
    /// The list is INTRUSIVE — each free region holds its own node
    /// (`next`, `len`) in its first bytes — and kept in address order, so a
    /// release coalesces with both neighbours and nothing bounds how many holes
    /// there are. 1496's form was a fixed table of 8 that dropped a region when
    /// full and dropped any split tail under 64 B, and those bytes were gone
    /// for good: measured under a churning workload (issue 1667), three live
    /// entries leaked the whole 74 KiB arena inside 20 000 create/release
    /// rounds. A hole that ends at `arena_used` is given back to the bump
    /// pointer instead of being listed.
    pub(crate) arena_free_head: usize,
    /// Issue 1631 — the region the most recent ENTRY allocation handed out,
    /// waiting for `emplace_entry` to record it in the entry's
    /// `CallbackMeta::arena_len`. Every registration allocates its entry and
    /// then emplaces it, so the pair is adjacent; a registration that fails
    /// between them leaves a stale value that the next allocation overwrites.
    pub(crate) pending_region: Option<FreedRegion>,
    pub(crate) entries: &'s mut [Option<CallbackMeta>],
    /// Phase 110.B — registered scheduling contexts. Slot 0 is
    /// auto-populated with a `Fifo` SC at construction; every entry
    /// without an explicit binding maps to it via
    /// `sched_context_bindings`.
    pub(crate) sched_contexts: &'s mut [Option<super::sched_context::SchedContext>],
    /// Per-entry SC binding parallel to `entries`. Defaults to
    /// `SchedContextId(0)` (the auto-created Fifo SC).
    pub(crate) sched_context_bindings: &'s mut [super::sched_context::SchedContextId],
    /// Phase 110.E — user-space sporadic-server budget state per
    /// Sporadic-class SC. Slot indices match `sched_contexts`; non-
    /// Sporadic slots stay `None`.
    pub(crate) sporadic_states: &'s mut [Option<super::sched_context::SporadicState>],
    /// Phase 110.E.b — atomic sporadic state + opaque platform-timer
    /// handle for ISR-driven refill. Populated by
    /// `register_sporadic_timer`; dropped on Executor `Drop` via the
    /// stored `destroy_fn`.
    #[cfg(feature = "alloc")]
    pub(crate) sporadic_atomic_states: &'s mut [Option<(
        portable_atomic_util::Arc<super::sched_context::AtomicSporadicState>,
        OpaqueTimerHandle,
    )>],
    /// Phase 110.G — major-frame length for time-triggered dispatch.
    /// `0` (default) disables the TT gate entirely; non-zero enables
    /// gating per
    /// `SchedContext.tt_window_offset_us / tt_window_duration_us`.
    pub(crate) major_frame_us: u32,
    pub(crate) trigger: Trigger,
    pub(crate) semantics: ExecutorSemantics,
    /// Node name for entities the executor registers on the node's behalf.
    /// Empty means unset — no liveliness tokens will be declared.
    pub(crate) node_name: heapless::String<64>,
    /// Phase 228.C — per-sched-task callback-group filter. Wildcard (register every
    /// callback — the single-sched-task degenerate case + today's behaviour) until
    /// [`set_active_groups`](Self::set_active_groups) names a non-empty set;
    /// after that this sched task's executor accepts only callbacks whose
    /// `.callback_group()` is in it, and skips the others at registration.
    ///
    /// phase-409 — CARVED, and the wildcard is a separate flag rather than an
    /// `Option` around the table, because the table itself no longer lives in
    /// the value. "Filtering with an empty set" and "not filtering" stay
    /// distinguishable, which is the whole content of the old `Option`.
    pub(crate) active_groups: super::storage::CarvedVec<'s, super::storage::ActiveGroup>,
    /// Whether [`active_groups`](Self::active_groups) is a filter at all.
    /// `false` = wildcard (the old `None`).
    pub(crate) active_groups_filtering: bool,
    /// Node namespace (default: "/").
    pub(crate) namespace: heapless::String<64>,
    /// Phase 104.C.2 — rclcpp-style `add_node` table. Holds the
    /// per-Node metadata (name, namespace, rmw, locator, default
    /// SchedContext) for every Node attached to this Executor. The
    /// implicit "primary" Node (NodeId(0)) mirrors `node_name` +
    /// `namespace` above and is auto-populated on first use.
    ///
    /// phase-409 — CARVED. `NodeId` IS an index into this table, so the
    /// carved vector must keep push order and never gain a `swap_remove`.
    pub(crate) nodes: super::storage::CarvedVec<'s, super::node_record::NodeRecord>,
    /// Phase 272 (RFC-0047) — config-seeded node → sched-context bindings, keyed by the node's
    /// fully-qualified `(name, namespace)` pair. `NodeBuilder::build` consults this table to set a
    /// node's `default_sched` when no explicit `.sched()` was given. Empty ⇒ every node stays
    /// `SchedContextId(0)` (byte-identical to pre-272 behaviour). Sized by `MAX_NODES` (at most
    /// one sched task per node — RFC-0047 OQ1).
    ///
    /// phase-409 — CARVED.
    pub(crate) node_sched_table: super::storage::CarvedVec<'s, super::storage::NodeSchedEntry>,
    /// Phase 273 (RFC-0047) — config-seeded per-callback-group sched bindings, keyed by the node's
    /// fully-qualified `(name, namespace)` pair PLUS the callback-group name. Overrides the node
    /// default for a callback created in that group. Empty ⇒ no per-group binding (node default
    /// stands). Sized by `MAX_CBS` — an upper bound on distinct callback-group bindings (you can
    /// never have more distinct group bindings than max callbacks).
    ///
    /// phase-409 (issue 0961) — CARVED, and it is the reason the phase exists:
    /// at ~168 B per slot this was `MAX_CBS` * 168 bytes INSIDE the value, so
    /// raising the handle limit from 14 to 36 — a fix for an unrelated failure —
    /// added ~3.7 KiB to the stack frame of every function that moves an
    /// `Executor`, and overflowed a 320 KiB part's main thread.
    pub(crate) group_sched_table: super::storage::CarvedVec<'s, super::storage::GroupSchedEntry>,
    /// Phase 305 W3 (issue 0255) — launch-baked per-node remap rules, keyed by
    /// the declaring node's `(name, namespace)` identity. Entries store the
    /// rule RAW (as written in launch); [`Self::resolve_entity_name`] expands
    /// both sides against the owning node's identity at lookup, via the shared
    /// `crate::names` seam (the same semantics the Rust `ExecutorSink` path
    /// applies). Declaration order is match order (first rule wins).
    /// Issue 0563 — CARVED, not inline. As a `heapless::Vec<RemapRule,
    /// MAX_REMAPS>` this one field was 6664 bytes of an 11632-byte `Executor`
    /// (57%), which is what made building an executor a ~9.3 KB stack
    /// temporary and overflowed the Zephyr Cortex-M main stack (issue 0552).
    /// It is the seventh sized table; phase-271 moved the other six here.
    /// `remap_len` is the fill cursor — occupied slots are `[0, remap_len)`.
    pub(crate) remap_table: &'s mut [Option<RemapRule>],
    pub(crate) remap_len: usize,
    /// Issue 1971 -- this executor's own launch remap table, when one was set
    /// on it ([`Self::set_launch_remaps`]); `None` reads the image's
    /// ([`super::launch_remap::launch_remaps`]), which the generated entry
    /// installs once before any sched task is set up. A borrow of `.rodata`, never
    /// a copy.
    pub(crate) launch_remaps: Option<&'static [super::launch_remap::LaunchRemap]>,
    /// Phase 258 (Track 2, 2a) — executor-owned component tick registry.
    /// Enrolled by [`Executor::enroll_component`] (from `nros`'s
    /// `install`/`register_node_borrowed`); each slot's `tick` runs at the
    /// tail of [`spin_once`](Self::spin_once); each slot's `drop` runs on
    /// `Executor::drop`. Bounded `MAX_NODES` (matches `nodes`).
    ///
    /// phase-409 — CARVED.
    pub(crate) component_slots: super::storage::CarvedVec<'s, ComponentSlot>,
    /// Issue 2146 -- callback slots the host DEFERS (`set_deferred`): the
    /// spin queues them instead of running them. One bit per slot.
    pub(crate) deferred_mask: super::slot_mask::SlotMask,
    /// Issue 2146 -- deferred slots queued by a spin and not yet run by
    /// `run_deferred` / `run_deferred_handle`.
    pub(crate) deferred_pending: super::slot_mask::SlotMask,
    /// Issue 2146 -- the host's `(notifier, ctx)`, called once per queueing.
    pub(crate) defer_notify: Option<(super::types::DeferNotify, *mut core::ffi::c_void)>,
    /// Phase 104.C.3 — extra sessions opened by `node_builder.rmw()`
    /// calls that named a backend different from the Executor's
    /// primary session. Indexed by `NodeRecord.session_idx`
    /// (1..=N maps to `extra_sessions[N-1]`; idx 0 is the primary
    /// `self.session`). Sized by `NROS_EXECUTOR_MAX_NODES` since one
    /// extra session per Node is the worst case.
    ///
    /// phase-409 — CARVED, and the biggest single win: `ConcreteSession` is
    /// 524 B on the island, so this table alone was ~3.1 KiB of the value.
    /// Declared AFTER `session` so field-order drop still closes the primary
    /// session before the extras (`CarvedVec` owns its elements' drop).
    pub(crate) extra_sessions: super::storage::CarvedVec<'s, session::ConcreteSession>,
    /// Issue 0436 — `(rmw_name, locator)` for each entry of `extra_sessions`,
    /// the extras' equivalent of `primary_identity`.
    ///
    /// Without it an extra session is ANONYMOUS, and
    /// `NodeBuilder::resolve_session_slot` could only recognise one by finding a
    /// previously-registered `NodeRecord` bound to it. Sessions opened by
    /// `open_multi*` have no such Node yet, so the FIRST `.rmw("zenoh")` node fell
    /// through to "open a new session" — a SECOND zenoh session, with an empty
    /// locator, which fails (see `primary_identity`'s note: zenoh-pico's global
    /// state is a process singleton). That is why the PX4 bridge could open both
    /// sessions and then fail to bind its outward Node.
    ///
    /// Written unconditionally by `open_multi*`, but the only READER is
    /// `NodeBuilder::resolve_session_slot`, which is `rmw-cffi`-gated — so
    /// without that feature the field is genuinely unread and the
    /// workspace's `-D dead_code` is right to say so. Allow it exactly
    /// there rather than blanket-allowing a field that must stay live in
    /// every configuration that can reach the reader.
    ///
    /// phase-409 — CARVED.
    #[cfg_attr(not(feature = "rmw-cffi"), allow(dead_code))]
    pub(crate) extra_session_ids: super::storage::CarvedVec<'s, super::storage::ExtraSessionId>,
    /// Phase 156 — primary session's rmw name + locator, captured
    /// at `open*` time so `NodeBuilder::resolve_session_slot`'s
    /// cache lookup can detect when a `.rmw(name).locator(loc)`
    /// matches the primary (slot 0) instead of falling through to
    /// `CffiRmw::open_with_rmw` and trying to open a SECOND
    /// session against the same backend. zenoh-pico's global state
    /// is a process singleton; opening twice fails. Empty when
    /// constructed via `from_session(_ptr)` without `open*`
    /// recording the metadata; in that case the cache check
    /// degrades to "always miss" (today's behaviour).
    ///
    /// (rmw name, locator), carved from the backing like the extras'
    /// identities.
    // #6565 -- it was two inline strings, 168 B on thumbv7m of every frame
    // that holds an executor by value (a board's boot, the rtic run closure).
    pub(crate) primary_identity: &'s mut super::storage::ExtraSessionId,
    // phase-359 W3 — `portable_atomic_util::Arc`, not `std::sync::Arc`. Same
    // atomically-refcounted pointer, available without `std`, and it compiles on
    // std too. W3 left the GATE on `std` because the public `halt_flag()` getter
    // was std-gated; W10 split that impl, so the field joined `wake_flag` on
    // `alloc`.
    //
    // Issue 1177 — the ALLOCATOR was never the requirement of the FLAG, only of
    // SHARING it. The flag is an `AtomicBool`; what needs an allocator is
    // `halt_flag()`, the getter that hands a caller its own refcounted handle to
    // set from a signal handler or another thread. Gating the flag on `alloc`
    // therefore gated the ability to STOP a no_std executor on a feature it does
    // not need -- and `nros-c`'s spin loop calls `cancel`/`is_halted`/
    // `enter_spin_loop`/`exit_spin_loop`/`is_spinning` unconditionally, so an
    // embedded image did not merely lose cancellation, it failed to compile.
    //
    // `HaltFlag` is the one type name that differs, so every reader below is
    // written once: `Arc<AtomicBool>` derefs to `AtomicBool`, so `load`/`store`
    // are identical on both sides and only construction and the getter are
    // cfg'd.
    pub(crate) halt_flag: HaltFlag,
    /// Is a spin loop running right now? — the observable behind
    /// `is_spinning()` (phase-417 W4.c, rclcpp's `Executor::is_spinning`).
    ///
    /// A plain atomic, not refcounted like `halt_flag`: nothing hands this one
    /// out. `halt_flag()` is a public getter that gives a caller its own
    /// handle to set from another thread; `spinning` is only ever set by the
    /// executor's own loops through `&self`, so it needs no shared ownership.
    ///
    /// Issue 1177 — this used to ride `alloc` "for the same reason the impl
    /// that reads it does". It never needed an allocator itself; it was gated
    /// by ASSOCIATION with `halt_flag`, and when that association turned out to
    /// be wrong this went with it.
    pub(crate) spinning: portable_atomic::AtomicBool,
    /// Phase 104.C.6 — shared executor wake flag. Any source of work
    /// (foreign thread handing off a callback, signal handler, future
    /// per-session vtable wake hook) sets this; `spin_once` swaps it to
    /// `false` on entry and, if it was `true`, polls every session with
    /// a 0-ms timeout instead of blocking. Lets one notification wake
    /// the executor regardless of which session the user is currently
    /// blocked on (the multi-RMW bridge case).
    // phase-359 W3 — ONE wake flag, both flavours. W2 had to leave this pair
    // alone because `wake_handle()` hands it out as a `std::sync::Arc`;
    // converting that signature is what lets the two collapse. Gated on
    // `alloc` (which `std` implies) because the Arc needs an allocator.
    #[cfg(feature = "alloc")]
    pub(crate) wake_flag: portable_atomic_util::Arc<portable_atomic::AtomicBool>,
    /// Phase 124.B.2 — wake condvar paired with `wake_flag`. The
    /// runtime-supplied wake callback (`nros_rmw_runtime_wake_cb` in
    /// nros-rmw-cffi) writes `wake_flag = true` AND signals the executor's
    /// `NodeWake` (a condvar pair, ~~`wake_cv`~~ / ~~`wake_mu`~~, before
    /// phase-359 W10). `spin_once` blocks on it with a deadline instead of
    /// calling `drive_io` with the user's timeout — sub-poll-period wake
    /// latency.
    ///
    /// Poll-only backends (NULL `set_wake_callback` slot) leave the
    /// cb uninstalled; the cv wait still fires on its deadline,
    /// then drive_io(0) drains whatever the backend's internal
    /// poll has buffered.
    /// Phase 130.3 — Zephyr+std uses `nros_platform_wake_*` (k_sem)
    /// instead of `std::sync::Condvar` because Zephyr's libc
    /// `pthread_cond_timedwait` hangs past its deadline. `None`
    /// when the platform provider didn't link a wake primitive
    /// (e.g. test builds with `rmw-cffi` but no `platform-*`
    /// feature); spin_once falls back to driving the transport
    /// for the full timeout in that case.
    // phase-359 W2 — ONE field, not one per flavour. `portable_atomic_util::Arc`
    // compiles on std too, and `std` implies `alloc`, so the std and alloc arms
    // were two spellings of the same thing. The inner `NodeWake` was already
    // shared; only the Arc differed.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) node_wake: Option<portable_atomic_util::Arc<super::node_wake::NodeWake>>,
    /// Phase 130.4 — true when at least one session's backend
    /// installed the wake callback. Drives whether `spin_once`
    /// uses the wake-primitive wait (`NodeWake` / `Condvar`) or
    /// just `drive_io(timeout_ms)`. Poll-only backends
    /// (XRCE-DDS-Client, the dust-DDS shim) leave this `false`;
    /// Cyclone sets it — it fills the slot and backs it with a real
    /// `dds_set_listener` listener; the wait then becomes a no-op sleep that
    /// starves reliable retransmission (Phase 127.C.4 root
    /// cause: server's `send_response` flushes 100 ms once, then a
    /// blind `wait_ms(100)` sleeps with zero session activity, so
    /// the agent's ACK arrives into a stalled session and reliable
    /// redelivery never fires).
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) has_async_wake: bool,
    /// phase-397 W2 — one bit per entry slot whose handle accepted an entity
    /// waker (`arm_entity_wake`): its arrivals mark [`WakeCtx::ready`] and wake
    /// this executor alone. A clear bit is an entry whose backend cannot
    /// attribute an arrival, which the session wake still covers. W3 needs
    /// both halves: the ready bits are only a complete answer when every live
    /// entry that can have data is attributed.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) entity_attributed: super::slot_mask::SlotMask,
    /// phase-397 W3 — attributed slots the NEXT spin must ask `has_data`
    /// about, although no arrival marked them: each one that was ready on
    /// this spin (dispatched or not, since a dispatch may leave data behind
    /// and a failed trigger dispatches nothing), one held mid-dispatch when
    /// its arrival came, and one just armed (its data may predate the
    /// registration, which the ABI says the caller closes with one
    /// `has_data`). A slot drops out the first spin its `has_data` is false.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) entity_recheck: super::slot_mask::SlotMask,
    /// #6466 -- the slots a pass that releases the lock around its
    /// callbacks is serving now. Another such pass over any of them is
    /// refused: two threads on one slot set would run a mutually exclusive
    /// group's members at once, since exclusion comes from one worker per
    /// level, not from a check at dispatch.
    pub(crate) pass_claimed: super::slot_mask::SlotMask,
    /// #6466 -- the levels a level runner has seated a worker on
    /// ([`Self::seat_level_worker`]), one bit per level.
    level_workers_seated: u32,
    /// Issue 2060 — attributed SUBSCRIPTION slots whose `has_data` the scan
    /// asks EVERY pass, arrival or not, because a status event is polled
    /// there. Every backend that carries subscription status events polls
    /// them from `has_data` (zenoh's deadline / liveliness / matched walk,
    /// Cyclone's `subscription_take_event` drain through the cffi adapter),
    /// and those are the events about NOTHING ARRIVING — the last publisher
    /// left, a deadline passed. A pushed slot is otherwise asked only after
    /// an arrival, so once the last sample was taken nothing asked again and
    /// the matched count never fell.
    ///
    /// Set by [`Executor::subscription_handle_mut`], the one road by which a
    /// status-event callback reaches an arena subscription's backend handle;
    /// cleared with the entry. A slot with no status callback is never in it,
    /// so an idle image that registered none still makes no probe at all —
    /// the phase-397 W3 property `readiness_probe_count` pins. No wake is
    /// added either: the cadence is the spin's own (one park per pass), and
    /// each backend rate-limits its own walk inside `has_data`.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) entity_status_polled: super::slot_mask::SlotMask,
    /// phase-397 W3 — `has_data` calls the readiness scan has made, for the
    /// test that proves a pushed spin makes none. Wrapping; read only through
    /// [`Executor::readiness_probe_count`].
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) readiness_probes: u32,
    /// phase-509 P3 (RFC-0108 D2) -- after every callback the dispatcher
    /// picks again from the ready set as it is now. Pushed readiness (an
    /// attributed slot's arrival) joins mid-pass always; a slot whose backend
    /// cannot attribute (XRCE, uORB, a mock) joins mid-pass only when this is
    /// set, by a `has_data` probe after each callback. Unset, such a slot is
    /// probed once per pass, at the scan. See
    /// [`Executor::set_reprobe_each_callback`] for the measured cost.
    pub(crate) reprobe_each_callback: bool,
    /// Phase 124.B.2 — opaque context Arc handed to backends via
    /// `set_wake_callback`. Lazy-allocated on first install; stays
    /// alive for the Executor's lifetime so the raw pointer stored
    /// in backends remains valid.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) wake_ctx: Option<portable_atomic_util::Arc<WakeCtx>>,
    /// Issue 1385 — has THIS executor handed `wake_ctx`'s pointer to a
    /// backend? The predicate `clear_wake_signal` reads at teardown.
    ///
    /// Not `wake_ctx.is_some()`: the ctx is also allocated by `signal_fd()`
    /// and by every guard condition, neither of which installs anything on a
    /// session. Clearing on those would clear a callback this executor never
    /// owned. (Since phase-436 a sched task over a BORROWED session does install: it
    /// joins the session's wake fan-out, and its teardown is leaving it.)
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) wake_cb_installed: bool,
    /// phase-436 — this executor's place in the wake fan-out of its PRIMARY
    /// session, when it has one. Every executor over a session joins the same
    /// entry, so an arrival wakes all of them, not only the one that happened
    /// to install into the backend's single slot. See `wake_fanout`.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) wake_membership: Option<super::wake_fanout::Membership>,
    /// phase-467 Row 8 — the graph-change target the BACKEND holds a pointer
    /// to, owned here.
    ///
    /// This box is the whole answer to issue 1385 on this path. The backend
    /// fires the graph-change edge from a transport or worker thread, so
    /// whatever it dereferences must outlive every such call — and the thing
    /// the caller has in hand is a `rcl_guard_condition_t` in ITS storage,
    /// which the caller may free or reuse at any time. Handing that pointer
    /// over would BE 1385. So the executor keeps its own handle to the same
    /// arena flag, at a heap address that does not move when the executor
    /// does, and [`clear_graph_change_signal`] retires the backend's pointer
    /// BEFORE this box drops.
    ///
    /// [`clear_graph_change_signal`]: Self::clear_graph_change_signal
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) graph_change_target: Option<alloc::boxed::Box<GuardCondition<'s>>>,
    /// Phase 124.B.7.c — lazily-allocated Linux signalfd worker.
    /// Owned by the Executor; spawned on first `signal_fd()` call.
    /// Drop joins the worker thread and closes the fd.
    #[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
    pub(crate) signal_fd: Option<WakeSignalFd>,
    /// Issue 1812 — CARVED from the backing's [`ParamHome`](super::storage::ParamHome)
    /// when the sizing carves a store; with `alloc`, one heap allocation
    /// otherwise. Without `alloc` there is no heap arm, and an executor whose
    /// backing carves no home refuses parameters by name instead.
    #[cfg(feature = "param-store")]
    pub(crate) params: Option<crate::param_store::Placed<'s, crate::param_store::ParamState<'s>>>,
    /// phase-382 W3' — the parameter store's slots, CARVED from this
    /// executor's backing and still uninitialised. Taken (left empty) the
    /// first time something builds the store; empty from the start when the
    /// sizing carved none, in which case the store comes from the heap.
    #[cfg(feature = "param-store")]
    pub(crate) param_slots: &'s mut [MaybeUninit<nros_params::ParameterSlot>],
    /// Issue 1812 — the services' home, CARVED beside the store's slots and
    /// still uninitialised. Taken with them; empty when the sizing carved no
    /// store.
    #[cfg(feature = "param-store")]
    pub(crate) param_home: &'s mut [MaybeUninit<super::storage::ParamHome>],
    /// Issue 1706 -- the parameter store's one allocation was refused by the
    /// platform heap. Recorded so the refusal is REPORTED once and not retried
    /// on every declaration: a retry cannot succeed on a heap that only shrinks
    /// from here, and on Zephyr each attempt prints its own `HEAP EXHAUSTED`.
    #[cfg(feature = "param-store")]
    pub(crate) param_store_refused: bool,
    /// phase-446 W6 -- the parameters each node's contract DECLARES, baked by
    /// the entry from the SystemModel. Empty (nothing checked) until an entry
    /// hands one over with [`Self::set_declared_params`].
    #[cfg(feature = "param-store")]
    pub(crate) declared_params: nros_params::DeclaredParams,
    /// phase-425 W3b — the `/clock` subscription this image installed, if any.
    /// `None` means no time source; the value is the handle so it can be
    /// cancelled when `use_sim_time` goes false.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) sim_time_source: Option<HandleId>,
    /// phase-425 W3b — the LAST REQUESTED state of `use_sim_time`, which is not
    /// the same thing as the installed state: a request can arrive before any
    /// node exists (`nros::main!` declares parameters BEFORE it registers
    /// components), and there is no node to hang a subscription on until then.
    /// `reconcile_ros_time_source` closes the gap on each spin.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) sim_time_requested: bool,
    /// Whether `use_sim_time` was ever stated to THIS executor.
    ///
    /// `sim_time_requested` alone cannot answer it: `false` is both "told to
    /// turn it off" and "never told anything", and the two license opposite
    /// actions on a PROCESS-GLOBAL gate. Without this, every executor that
    /// never heard of the parameter wrote `set_active(false)` on its first
    /// spin -- because the gate defaults to TRUE, so `false != is_active()`
    /// held -- and switched off a simulated clock somebody else installed.
    /// One `cargo test` process is exactly that situation: 344 sibling tests
    /// spin an executor each, and the sim-time test failed 3 runs of 3 while
    /// passing alone.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) sim_time_stated: bool,
    /// The `use_sim_time` reconciliation is creating the `/clock`
    /// subscription right now: the runtime's own endpoint, which
    /// `open_subscription` marks as runtime-created. Not set by an
    /// application's own `install_ros_time_source`.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) sim_time_installing: bool,
    /// phase-430 W1 — the one-shot that says "`use_sim_time` is on and `/clock`
    /// has never spoken", so a MISCONFIGURED image is distinguishable from a
    /// merely PAUSED one. Armed when the source attaches, disarmed by the first
    /// sample or by the report. The policy, and the argument for its unit, are
    /// in [`crate::time_source::SilenceWatch`].
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) sim_time_silence: crate::time_source::SilenceWatch,
    /// The declared endpoint inventory's seal for this executor's nodes
    /// (`Executor::seal_inventory`): `None` until the first spin seals them,
    /// then `Some(verdict)`, where the verdict is the `init` row found with
    /// fewer registrations than its count, if any. Every later `spin`,
    /// `spin_some` and `spin_period` returns that row too, since the endpoint
    /// can no longer be created. One field, not a flag beside it: the
    /// executor's size is budgeted.
    pub(crate) inventory_seal: Option<Option<crate::declared_inventory::InventoryEntryRef>>,
    /// RFC-0128 D1 (phase-554 W1): one REP-2002 state machine PER managed
    /// node, keyed by the node it is served under. A heap table, so the
    /// `Executor` value holds one `Vec` header whatever the node count (the
    /// size ceiling of issue 0961); bounded by the node table, since a
    /// managed node is a node.
    #[cfg(feature = "lifecycle-services")]
    pub(crate) lifecycle: alloc::vec::Vec<crate::lifecycle_services::LifecycleEntry>,
    /// Wall-clock instant at which the previous `spin_once` exited. The
    /// timer delta on the next call is measured from this point so any
    /// time the caller spent between `spin_once` invocations (e.g. an
    /// explicit `thread::sleep`) counts toward timer accumulation just
    /// like time spent inside `drive_io`.

    /// Monotonic clock endpoint for no_std timer accounting.
    // phase-359 W4 — ONE field. The std twin held an `Instant`; both now hold
    // µs from the single `now_us()` read.
    pub(crate) last_spin_end_us: Option<u64>,
    /// The executor's monotonic µs clock: `ExecutorConfig::clock_us` when the
    /// caller supplied one, else [`default_clock_us_fn`].
    ///
    /// phase-359 W10 — no longer `no_std`-only. The std build read an
    /// `Instant` through a separate field instead, which is how "what time is
    /// it" had two answers in one crate.
    pub(crate) clock_us_fn: Option<fn() -> u64>,

    /// Consecutive `drive_io` failures on the PRIMARY session (issue 0324).
    ///
    /// Reset to 0 by any successful drive. A session that has died — router
    /// gone, lease expired, socket closed — used to keep returning `Ok(())`
    /// from `spin()` forever: the node looked alive, publishes went nowhere,
    /// and no callback fired. Nothing in the crate could report it; a
    /// `git grep` for a health surface found none, so every such
    /// investigation started from packet captures (issue 0268 burned days
    /// this way).
    ///
    /// A COUNTER rather than propagating the error out of `spin_once`,
    /// deliberately: `drive_io` returns `Err` for any non-OK backend code, and
    /// whether a benign poll timeout maps to one is backend-specific. Aborting
    /// the spin on a single failure would risk turning a transient into a dead
    /// node. A counter cannot regress behaviour and still makes the condition
    /// observable via [`Executor::session_io_failures`].
    pub(crate) consecutive_io_failures: u32,
    /// Issue 2576 — the primary session's backend said the peer no longer
    /// holds it (`TransportError::SessionLost`: an XRCE Agent that restarted).
    /// Unlike a failure the counter above tallies, this is a verdict, and it
    /// does not clear: the session will never do I/O again. See
    /// [`Executor::session_lost`].
    pub(crate) session_lost: bool,
    /// RFC-0052 W3b.2 — wall-clock (epoch µs) source for age monitors.
    pub(crate) epoch_us_fn: Option<fn() -> u64>,
    /// phase-483 W3 — the component registration frame the `nros` facade
    /// installs for the duration of a component's `register`, so the
    /// declarative entity constructors on [`Node`](super::node::Node) can reach
    /// the sink that owns the component's cell. Opaque here: nros-node sits
    /// below the crate that defines the frame. `None` outside a registration.
    pub(crate) component_frame: Option<core::ptr::NonNull<()>>,
    /// RFC-0052 W3b.4 — baked contract-monitor table (empty = uncontracted
    /// image; every monitor path below folds away).
    pub(crate) monitor_table: &'static [super::monitor::MonitorSpec],
    pub(crate) monitor_states: [super::monitor::MonitorState; super::monitor::MAX_MONITORS],
    /// Alive supervision, one record per SchedContext: dispatches are counted
    /// in the dispatch path where the SC index is already resolved, and read
    /// once per monitor tick. CARVED from the backing like `sporadic_states`.
    /// It began as an inline `[_; MAX_SC]` pair on the claim that `MAX_SC` is a
    /// build-time constant; it is a SIZING KNOB (`ExecutorSizing::sc`), so the
    /// header grew with it and `the_executor_value_does_not_scale_with_the_knobs`
    /// caught it (issue 0961).
    pub(crate) alive_slots: &'s mut [super::monitor::AliveSlot],
    /// phase-476 W0 — per-callback-slot lifetime tags, parallel to
    /// `entries`: the generation a handle must match, and the owning node.
    pub(crate) slot_tags: &'s mut [super::types::SlotTag],
    /// #6328 (RFC-0151 D10) -- per-callback-slot counters, parallel to
    /// `entries`, carved in the backing (they scale with the slot count).
    pub(crate) callback_counters: &'s mut [super::callback_counters::CallbackCounters],
    /// W3b.5 — baked subscriber age-contract table (empty = none).
    pub(crate) age_table: &'static [super::monitor::AgeMonitorSpec],
    pub(crate) age_states: [super::monitor::AgeState; super::monitor::MAX_AGE_MONITORS],
    /// phase-462 W3b — baked hazard table (empty = no contracted hazard). Its
    /// state lives in the rows' own `static` cells, so a hazard costs this
    /// value nothing.
    pub(crate) hazard_table: &'static [super::monitor::HazardSpec],
    /// phase-462 W4 -- the baked mode variants of the two monitor tables,
    /// index = mode id (0 = the base). Empty for an image with no modes.
    pub(crate) mode_tables: &'static [super::monitor::ModeTables],
    /// phase-462 W4 -- the last mode request this executor saw, and the mode
    /// whose tables it judges by. They differ only after a request for a mode
    /// this executor has no table for.
    pub(crate) mode_seen: u16,
    /// phase-462 W4c -- monotonic ms of the previous mode check, the start
    /// of the window a request seen at this one could have waited in.
    pub(crate) mode_checked_ms: Option<u32>,
    pub(crate) mode_applied: u16,
    /// W3b.5 — hook invoked on `DeadlineAction::Fault` (panic when unset).
    pub(crate) fault_fn: Option<fn(&super::monitor::Violation)>,
    /// phase-503 — the reaction hook and its context: called when a
    /// supervised route passes its deadline (`route-deadline-runtime`), and on
    /// `DeadlineAction::Fault` when no `fault_fn` is set.
    pub(crate) reaction_hook: Option<(super::monitor::ReactionHookFn, *mut core::ffi::c_void)>,
    /// phase-509 P9b (RFC-0108 "As built in P9b") -- the lock every path that
    /// touches this executor takes once a second thread can reach it (one
    /// worker per level over one executor). `None` -- every one-level image --
    /// makes each guard a no-op. Read through a raw pointer by
    /// [`super::exec_lock::ExecGuard::acquire`], so it is written only while
    /// no second thread exists.
    pub(crate) exec_lock: Option<super::exec_lock::ExecLock>,
    /// phase-509 P9b item 2 -- the callbacks running in an open window, one
    /// record per window, each in its pass's frame (`exec_lock::Running`).
    /// Read and written only under the lock; null while no window is open.
    pub(crate) running: *mut super::exec_lock::Running,
    /// Issue 0515 — the spin cadence audit runs once, on the first spin
    /// that carries a non-zero timeout (which is where the sched task's
    /// declared spin period becomes visible to the executor).
    pub(crate) spin_quantization_checked: bool,
    /// phase-436 W1 — the cadence the quantization audit (issue 0515) actually
    /// ran against. Recorded because the audit only LOGS: without this a
    /// regression that fed it the wrong number is invisible to a test, and
    /// capping the park by the timer deadline is exactly such a regression
    /// waiting to happen.
    pub(crate) spin_quantization_us: u64,
    /// Release jitter: worst observed lateness of a `spin_period` wake
    /// against its own nominal schedule, in microseconds.
    ///
    /// Issue 0515 added a STATIC audit for one cause of cadence error --
    /// a period that is not a multiple of the spin period. Nothing measured
    /// the actual release instants, and `audit_spin_quantization` says so in
    /// as many words: "the rate is preserved and no activation is dropped,
    /// so every runtime rule is (correctly) silent -- the jitter stays
    /// invisible until someone measures cadence on target."
    ///
    /// This is that measurement, and it is the one `cyclictest` exists to
    /// report: the deviation between a timer's programmed wake-up and the
    /// instant the task actually resumed, whose MAXIMUM is the figure of
    /// merit for a real-time system.
    ///
    /// `spin_period` already holds both numbers -- `next_us` is the nominal
    /// deadline and `now_us()` the actual -- and when the loop is late it
    /// skips the sleep and discards the difference. That difference is the
    /// jitter.
    pub(crate) max_release_jitter_us: u64,
    /// Clock reading at the previous `spin_once` entry, for the interval the
    /// jitter is measured over. `None` until the first spin, and reset by
    /// `clear_release_jitter_stats` so a window starts clean.
    pub(crate) last_spin_entry_us: Option<u64>,
    /// phase-474 I11 -- the release grid of a `spin_once(timeout)` loop with
    /// no declared cadence. See [`ReleaseGrid`].
    pub(crate) grid: ReleaseGrid,
    /// Jitter high-water at the previous `release-jitter-runtime` check, so
    /// the rule reports the DELTA. Same shape as `overruns_reported` on a
    /// timer header, and for the same reason: a maximum that has not moved
    /// is the fault already reported, not a new one.
    pub(crate) jitter_reported_us: u64,
    /// phase-509 P6 (RFC-0108 D3) -- this executor's one worker: its band
    /// (every dispatch level), its park (RFC-0106) and its stack record. The
    /// fields moved here from the executor unchanged; `Executor` is the
    /// one-level facade over the scheduler / worker split.
    pub(crate) worker: super::scheduler::Worker,
    /// The pacing quantum the spin loop was last driven at, in microseconds.
    /// This is the bound the jitter rule judges against -- the caller's own
    /// declared cadence, so nothing further has to be declared.
    pub(crate) spin_nominal_us: u64,
    /// Cadence DECLARED by the driver, in microseconds; `0` = not declared.
    ///
    /// Takes precedence over the `spin_once` timeout when judging release
    /// jitter, because the two are not the same quantity. The timeout is how
    /// long a spin may BLOCK waiting for work; the cadence is how often the
    /// loop intends to come round. A driver that blocks up to 10 ms and then
    /// sleeps 30 ms has a 30 ms cadence and a 10 ms timeout, and judging it
    /// against the timeout reports a loop that is late on every single wake.
    pub(crate) spin_nominal_declared_us: u64,
    /// phase-436 A2b -- the declared cadence is met by the `spin_once` WAIT
    /// itself (`set_spin_nominal_wait_paced_us`), not by a sleep the caller
    /// adds between spins (`set_spin_nominal_us`). A wait-paced cadence runs
    /// on the release grid and is worth one park granule; a self-paced one is
    /// judged from entry to entry and is worth a microsecond.
    pub(crate) spin_nominal_wait_paced: bool,
    /// Wakes that were already past their nominal deadline, and wakes total.
    ///
    /// The maximum alone cannot distinguish one bad wake from a loop that is
    /// late every single cycle, and those are different faults: the first is
    /// a glitch, the second means the period cannot be met at all.
    pub(crate) late_wakes: u32,
    pub(crate) total_wakes: u32,
    /// phase-436 A2c -- late wakes whose lateness exceeds the granularity the
    /// measurement was made at (`release_jitter_granularity_us`). On a loop
    /// paced by a tick-granular park nearly every wake is late by a fraction
    /// of a tick, by design; `late_wakes` counts those, this does not.
    pub(crate) late_wakes_beyond_granule: u32,
    /// Issue 0514 / 1635 / phase-474 I1 -- what happens to a detected contract
    /// violation: the log switch, the drain-and-report hook, the image's sink,
    /// and the ring (CARVED, phase-409) with its total and dropped counters.
    /// See [`super::monitor::ViolationChannel`].
    pub(crate) violations: super::monitor::ViolationChannel<'s>,
    /// RFC-0128 D8 (phase-554 W3 slice B) -- an executor-level entity whose
    /// open waits for the PRIMARY node: `(hook, ctx, arg)`, installed by
    /// [`Self::open_on_primary_node`] and taken by the node table the moment
    /// `NodeId::PRIMARY` is registered. The `/diagnostics` reporter is armed
    /// before any node exists, and its publisher belongs to the primary node.
    pub(crate) primary_node_hook: Option<(PrimaryNodeHook, usize, u32)>,
    /// Issue 0790 — hooks that run BEFORE the session is closed, while every
    /// entity still works. The load-bearing half: a device releasing a bus or
    /// parking an actuator has to publish its final state / answer its last
    /// request from HERE, because after teardown it cannot.
    ///
    /// `[Option<_>; N]` rather than a `heapless::Vec`, deliberately: the handle
    /// a caller holds IS the slot index, so a removal must leave every other
    /// index where it was. A `Vec`'s `swap_remove` would silently re-point one
    /// live handle at a different callback, and its `remove` would re-point all
    /// of them. Clearing a slot to `None` also lets the next registration reuse
    /// it, which a fill cursor could not.
    pub(crate) pre_shutdown_hooks:
        [Option<super::types::ShutdownHook>; crate::config::MAX_SHUTDOWN_CBS],
    /// Issue 0790 — hooks that run AFTER the session is closed. rclcpp's
    /// `add_on_shutdown_callback` / `rclcpp::on_shutdown`. See
    /// [`Self::pre_shutdown_hooks`] for why this is an array.
    pub(crate) on_shutdown_hooks:
        [Option<super::types::ShutdownHook>; crate::config::MAX_SHUTDOWN_CBS],
    /// Issue 2576 — the default backing an `alloc` open took, given back when
    /// the executor drops so a re-open reuses it. MUST stay the LAST field:
    /// fields drop in declaration order, and it may only drop once nothing
    /// else can reach the arena. See [`super::backing::OwnedBacking`].
    #[cfg(all(any(has_rmw, test), feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) owned_backing: super::backing::OwnedBacking,
}

impl<'s> Executor<'s> {
    /// phase-271 — assemble an executor over already-carved, caller-owned
    /// storage (`slices`, from [`super::storage::carve`]). Fills every
    /// non-storage field and reserves SC slot 0 for the default Fifo SC (carve
    /// left it `None`). The single builder shared by every constructor path.
    fn assemble(session: SessionStore, slices: super::storage::ExecutorSlices<'s>) -> Self {
        let super::storage::ExecutorSlices {
            arena,
            entries,
            sched_contexts,
            sched_context_bindings,
            sporadic_states,
            #[cfg(feature = "alloc")]
            sporadic_atomic_states,
            remaps,
            nodes,
            extra_sessions,
            extra_session_ids,
            primary_session_id,
            node_sched_table,
            component_slots,
            active_groups,
            group_sched_table,
            monitor_violations,
            alive_slots,
            slot_tags,
            callback_counters,
            params: param_slots,
            param_home,
            owned_session: _,
        } = slices;
        // phase-382 W3' — only an executor that can build a store keeps the
        // carved slots; without `param-services` the region (sized by the
        // build, not by a feature, so the layout never depends on one) is
        // simply never initialised. The services' home (issue 1812) is
        // zero-sized without the feature.
        #[cfg(not(feature = "param-store"))]
        let _ = (param_slots, param_home);
        // Slot 0 = the auto-created default Fifo SC (see field doc). carve
        // initialised the whole table to `None`; populate the reserved slot.
        if let Some(slot0) = sched_contexts.first_mut() {
            *slot0 = Some(super::sched_context::SchedContext::default());
        }
        // phase-412 -- stamp the self-report before anything can fail. `init`
        // is idempotent, so an image with two executors need not decide which
        // one owns the record, and `note_arena_capacity` records the slice this
        // executor was actually handed rather than the compiled constant: the
        // arena's placement is the caller's choice (issue 0900), so the two can
        // legitimately differ and the difference is worth seeing.
        crate::boot_report::init();
        crate::boot_report::note_arena_capacity(arena.len());
        crate::boot_report::checkpoint(crate::boot_report::Stage::ExecutorReady);
        Self {
            // `assemble` is reached from session-only entry points that have no
            // config, so 0 is the floor rather than a choice; `open_in` and any
            // binding that knows better overwrite it via `set_domain_id`.
            domain_id: 0,
            session,
            arena: ArenaRef::new(arena),
            arena_used: 0,
            arena_free_head: ARENA_FREE_NONE,
            pending_region: None,
            entries,
            sched_contexts,
            sched_context_bindings,
            sporadic_states,
            #[cfg(feature = "alloc")]
            sporadic_atomic_states,
            major_frame_us: 0,
            trigger: Trigger::Any,
            semantics: ExecutorSemantics::RclcppExecutor,
            node_name: heapless::String::new(),
            active_groups,
            active_groups_filtering: false,
            nodes,
            node_sched_table,
            group_sched_table,
            remap_table: remaps,
            remap_len: 0,
            launch_remaps: None,
            component_slots,
            deferred_mask: super::slot_mask::SlotMask::EMPTY,
            deferred_pending: super::slot_mask::SlotMask::EMPTY,
            defer_notify: None,
            extra_sessions,
            extra_session_ids,
            primary_identity: primary_session_id,
            namespace: {
                let mut ns = heapless::String::new();
                let _ = ns.push_str("/");
                ns
            },
            // Issue 1177 -- the only cfg the halt flag still needs. `HaltFlag`
            // is refcounted with an allocator and plain without one, and
            // nothing below this line can tell the difference.
            #[cfg(feature = "alloc")]
            halt_flag: portable_atomic_util::Arc::new(portable_atomic::AtomicBool::new(false)),
            #[cfg(not(feature = "alloc"))]
            halt_flag: portable_atomic::AtomicBool::new(false),
            spinning: portable_atomic::AtomicBool::new(false),
            #[cfg(feature = "alloc")]
            wake_flag: portable_atomic_util::Arc::new(portable_atomic::AtomicBool::new(false)),
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            node_wake: super::node_wake::NodeWake::new().map(portable_atomic_util::Arc::new),
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            wake_ctx: None,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            wake_cb_installed: false,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            wake_membership: None,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            graph_change_target: None,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            has_async_wake: false,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            entity_attributed: super::slot_mask::SlotMask::EMPTY,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            entity_recheck: super::slot_mask::SlotMask::EMPTY,
            pass_claimed: super::slot_mask::SlotMask::EMPTY,
            level_workers_seated: 0,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            entity_status_polled: super::slot_mask::SlotMask::EMPTY,
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            readiness_probes: 0,
            // Phase 141.A.3 — alloc-mode wake state init. Constructed
            // eagerly (NodeWake allocation) so the runtime cb can be
            // installed lazily on first session without a fallible
            // alloc inside spin_once. `None` when the platform
            // provider reports the primitive unavailable (matches
            // the std-RTOS path's `node_wake: Option<...>`).
            #[cfg(all(feature = "signal-fd-wake", target_os = "linux"))]
            signal_fd: None,
            #[cfg(feature = "param-store")]
            params: None,
            #[cfg(feature = "param-store")]
            param_slots,
            #[cfg(feature = "param-store")]
            param_home,
            #[cfg(feature = "param-store")]
            param_store_refused: false,
            #[cfg(feature = "param-store")]
            declared_params: nros_params::DeclaredParams::EMPTY,
            #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
            sim_time_source: None,
            #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
            sim_time_requested: false,
            #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
            sim_time_stated: false,
            #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
            sim_time_installing: false,
            inventory_seal: None,
            #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
            sim_time_silence: crate::time_source::SilenceWatch::new(),
            #[cfg(feature = "lifecycle-services")]
            lifecycle: alloc::vec::Vec::new(),
            // Initialise the spin endpoint to construction time so the
            // very first `spin_once` credits time the caller spent
            // *before* it (e.g. setup, an explicit pre-spin sleep) just
            // like time spent between later calls.
            // One field, one seed now (phase-359 W10): the clock is absolute
            // on every flavour, so it is READ here rather than assumed to be
            // zero at construction. The std arm used to seed `Some(0)` because
            // its epoch WAS construction; with one provider that special case
            // is gone.
            last_spin_end_us: default_clock_us_fn().map(|clock| clock()),
            clock_us_fn: default_clock_us_fn(),
            consecutive_io_failures: 0,
            session_lost: false,
            // RFC-0052 W3b.5 — a build with a wall clock gets one by default so
            // age monitors activate without extra wiring; a build with neither a
            // platform port nor a host gets `None`, and its board installs
            // `config.epoch_us` in `from_session_in`/`open`.
            //
            // phase-359 W10 — the cfg pair that used to be here moved into
            // `default_epoch_us_fn`, beside the `default_clock_us_fn` it
            // mirrors. (The old comment pointed at "the `not(std)` blocks
            // above" for the board install; those blocks are no longer
            // cfg-gated — the config override applies on every flavour now.)
            epoch_us_fn: super::types::default_epoch_us_fn(),
            component_frame: None,
            monitor_table: &[],
            monitor_states: [super::monitor::MonitorState::default(); super::monitor::MAX_MONITORS],
            age_table: &[],
            age_states: [super::monitor::AgeState::default(); super::monitor::MAX_AGE_MONITORS],
            hazard_table: &[],
            mode_tables: &[],
            mode_seen: 0,
            mode_checked_ms: None,
            mode_applied: 0,
            fault_fn: None,
            reaction_hook: None,
            exec_lock: None,
            running: core::ptr::null_mut(),
            spin_quantization_checked: false,
            reprobe_each_callback: REPROBE_EACH_CALLBACK_DEFAULT,
            spin_quantization_us: 0,
            max_release_jitter_us: 0,
            last_spin_entry_us: None,
            grid: ReleaseGrid {
                period_us: 0,
                next_us: 0,
                skipped: 0,
            },
            jitter_reported_us: 0,
            worker: super::scheduler::Worker::one_level(),
            spin_nominal_us: 0,
            spin_nominal_declared_us: 0,
            spin_nominal_wait_paced: false,
            late_wakes: 0,
            total_wakes: 0,
            late_wakes_beyond_granule: 0,
            violations: super::monitor::ViolationChannel::new(monitor_violations),
            primary_node_hook: None,
            alive_slots,
            slot_tags,
            callback_counters,
            // Issue 0790 — both phase tables start empty. An image that
            // registers nothing pays these `None`s and a two-slot scan at
            // teardown, and nothing else.
            pre_shutdown_hooks: [None; crate::config::MAX_SHUTDOWN_CBS],
            on_shutdown_hooks: [None; crate::config::MAX_SHUTDOWN_CBS],
            #[cfg(all(any(has_rmw, test), feature = "alloc", feature = "rmw-cffi"))]
            owned_backing: super::backing::OwnedBacking::NONE,
        }
    }

    /// Create an owning executor over caller-supplied `backing`, sized by
    /// `sizing`. The core, non-generic, per-entry entry point (the `alloc`
    /// [`from_session`](Self::from_session) convenience leaks a default backing
    /// and calls this; the macro / C FFI pass an entry-sized backing).
    ///
    /// # Safety
    /// `backing` must be ≥ `sizing.u64_len()` words, stay alive for `'s`, and
    /// not be otherwise accessed while the executor lives (it aliases it).
    /// A `sizing.cbs` above `MAX_CALLBACK_SLOTS` (the slot masks' width)
    /// carves that many slots (`storage::callback_slots`), issue 2541.
    pub(crate) unsafe fn from_session_in(
        session: session::ConcreteSession,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Self {
        // SAFETY: forwarded from this fn's contract; no external slot.
        unsafe { Self::from_session_in_with_session_slot(session, backing, sizing, None) }
    }

    /// [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in) with an external owned-session slot (see
    /// [`open_multi_in_with_session_slot`](Self::open_multi_in_with_session_slot)).
    ///
    /// # Safety
    /// As `from_session_in`, and `session_slot` as `SessionStore::owned` requires.
    pub(crate) unsafe fn from_session_in_with_session_slot(
        session: session::ConcreteSession,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
        session_slot: Option<core::ptr::NonNull<MaybeUninit<session::ConcreteSession>>>,
    ) -> Self {
        let mut slices = unsafe { super::storage::carve(backing, sizing) };
        // Issue 2845 -- the session goes into a slot derived from a raw pointer:
        // the caller's (outside the backing), else the backing's own when the
        // sizing carved one, so a pointer shared to it is not the executor's.
        let carved = slices.owned_session.take();
        let slot = session_slot.or(carved);
        // SAFETY: `carve` derived `slot` from the backing's raw pointer, sized
        // and aligned for one session, and handed it to nothing else.
        let store = unsafe { SessionStore::owned(session, slot) };
        Self::assemble(store, slices)
    }

    /// Create a borrowing executor over caller-supplied `backing`, sized by
    /// `sizing`. Counterpart to [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in) for
    /// the per-sched-task / C model (the session is borrowed, not owned).
    ///
    /// # Safety
    /// - `session_ptr` must point to a valid session that outlives the executor
    ///   and is not moved/dropped while it exists.
    /// - `backing` obligations as in [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in).
    pub(crate) unsafe fn from_session_ptr_in(
        session_ptr: *mut session::ConcreteSession,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Self {
        let slices = unsafe { super::storage::carve(backing, sizing) };
        Self::assemble(
            SessionStore::Shared(session_ptr, Ownership::Borrowed),
            slices,
        )
    }
}

impl Executor<'static> {
    /// Create an executor from an already-opened session, using the build-time
    /// default sizing (`MAX_CBS`/`MAX_SC`/`ARENA_SIZE`). Convenience for
    /// std/alloc callers that don't size per-entry: it leaks a default-sized
    /// backing (executor-lifetime, one-time) and calls
    /// [`from_session_in`](crate::executor::ffi::ExecutorFfi::from_session_in). Per-entry sizing goes through
    /// the macro / `open_in` instead.
    #[cfg(feature = "alloc")]
    pub fn from_session(session: session::ConcreteSession) -> Self {
        let sizing = super::storage::ExecutorSizing::DEFAULT.owning();
        // SAFETY: the backing is exactly `sizing.u64_len()` words,
        // `'static`, and uniquely owned by this executor.
        unsafe { Self::from_session_in(session, default_backing(sizing), sizing) }
    }

    /// [`from_session`](Self::from_session) with an [`ExecutorConfig`], so a
    /// caller that brings its own session can also bring its own clock.
    ///
    /// `from_session` takes no config, and that is
    /// the path the no-port population uses: it accepts any `Session`, so a
    /// consumer with a non-cffi backend reaches the executor through it and had
    /// NO way to install `clock_us`. An earlier change argued the `std`-without-a-
    /// port clock fallbacks could go because "a caller with a clock installs it
    /// through `ExecutorConfig::clock_us`" — true for `open`, false here, which
    /// is half of why that deletion was reverted.
    ///
    /// Only the timing sources are read from `config`; identity (locator,
    /// domain, names) belongs to the session the caller already opened. As in
    /// [`open_in`](Self::open_in), a `None` field does NOT clobber the
    /// platform default — it means "not specified" (an earlier bug).
    #[cfg(feature = "alloc")]
    pub fn from_session_with(
        session: session::ConcreteSession,
        config: &super::types::ExecutorConfig<'_>,
    ) -> Self {
        let mut executor = Self::from_session(session);
        if let Some(clock) = config.clock_us {
            executor.clock_us_fn = Some(clock);
            executor.last_spin_end_us = Some(clock());
        }
        if let Some(epoch) = config.epoch_us {
            executor.epoch_us_fn = Some(epoch);
        }
        executor
    }

    /// Create an executor from a borrowed session pointer, default-sized. The
    /// `alloc` convenience wrapper over
    /// [`from_session_ptr_in`](Self::from_session_ptr_in) — leaks a default
    /// backing so existing callers keep the zero-storage-arg signature.
    ///
    /// # Safety
    /// - `session_ptr` must point to a valid, initialized session that lives at
    ///   least as long as this executor.
    /// - The caller must not move or drop the session while the executor exists.
    #[cfg(feature = "alloc")]
    pub(crate) unsafe fn from_session_ptr(session_ptr: *mut session::ConcreteSession) -> Self {
        let sizing = super::storage::ExecutorSizing::DEFAULT;
        // SAFETY: the backing as in `from_session`; session_ptr contract
        // forwarded to `from_session_ptr_in`.
        unsafe { Self::from_session_ptr_in(session_ptr, default_backing(sizing), sizing) }
    }
}

/// phase-474 I11 -- the release grid of a `spin_once(timeout)` loop with no
/// declared cadence: the period it was built for (`0` = no grid yet), the next
/// scheduled release, and the releases skipped because the loop came back a
/// whole period or more after they were due (the timer `Skip` policy: the
/// latest due point is served once, the older ones are dropped and counted,
/// never released in a burst). The park is bounded by `next_us`, so a loop is
/// released on `anchor + k * period` instead of `period` after its previous
/// spin ended. Scales with no knob; named in the header-size budget.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReleaseGrid {
    pub(crate) period_us: u64,
    pub(crate) next_us: u64,
    pub(crate) skipped: u32,
}

/// The two cadences a `period_us` timer alternates between under a `spin_us`
/// spin period, or `None` when the audit (issue 0515) has nothing to say.
///
/// Split out of `audit_spin_quantization` so the decision can be asserted:
/// the audit only LOGS, so a regression in what it decides is otherwise
/// invisible to a test.
///
/// `None` for a period of zero, for a period that divides the spin period —
/// and, since issue 1321, for a timer whose activations are NOT paced by the
/// spin period at all. The warning's arithmetic is wall microseconds on both
/// sides; a `Ros` timer's activations are quantised by the `/clock` STEP, so
/// the sentence it would print ("activations will alternate between X and Y
/// us") is about nothing.
pub(crate) fn spin_quantization_span(
    clock_source: TimerClockSource,
    period_us: u64,
    spin_us: u64,
) -> Option<(u64, u64)> {
    if spin_us == 0 || period_us == 0 || period_us.is_multiple_of(spin_us) {
        return None;
    }
    // phase-521 W6 — an entry's idle budget is no cadence: its park ends at
    // each timer's own deadline, so nothing quantizes.
    if spin_us >= ENTRY_IDLE_BUDGET.as_micros() as u64 {
        return None;
    }
    if !clock_source.remaining_is_wall_time() {
        return None;
    }
    let early_us = (period_us / spin_us) * spin_us;
    Some((early_us, early_us.saturating_add(spin_us)))
}

/// Which deadline source bounded the last park.
///
/// Attribution is what turns "why did we wake" from a guess into a number.
/// Recording it costs one byte per spin and is the difference between a
/// schedulability argument you can audit and one you have to trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WakeSourceId {
    /// The `spin_once` caller's own timeout — always a member of the source
    /// set, which is why the park is never unbounded.
    CallerBudget,
    /// A registered timer's next expiry (issue 1192).
    Timer,
    /// The backend's next internal event (lease keepalive, heartbeat,
    /// ACK-NACK). Folded into the same `min` as everything else rather than
    /// capping the budget separately upstream, so one rule decides the park
    /// and one attribution explains it.
    Session,
    /// A source the PLATFORM registered: a `k_poll` event set, an `epoll`
    /// group, a FreeRTOS queue set, a ThreadX event-flags group, or a
    /// bare-metal device ISR. The core never names an RTOS; it only asks each
    /// registered source when it will next need the executor.
    Platform(u8),
    /// phase-503 — the earliest deadline of a pending supervised route: the
    /// park ends there so `route-deadline-runtime` judges it on time.
    RouteDeadline,
    /// The earliest close of an open contract-monitor window: an age row's
    /// silence window (its `max_age_ms` or armed contract `deadline`) or a
    /// `min-rate-runtime` window. The park ends there so a rule judged by the
    /// clock, not by an arrival, judges on time (#6586).
    MonitorWindow,
}

/// How many platform sources one executor can carry. A plain const, not a
/// sizing knob: the table is inline, so no allocator is required on the no_std
/// targets this seam mainly exists for.
pub const MAX_WAKE_SOURCES: usize = 8;

/// phase-521 W3 -- the most `ReadinessSource::Waitable` handles one park
/// multiplexes: one per session of a sched task, and the POSIX port's own cap.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
pub(crate) const MAX_WAITABLE_HANDLES: usize = 8;

/// When this source will next need the executor, in the executor's clock,
/// as microseconds FROM NOW.
///
/// `u64::MAX` means "nothing pending" — the source does not shorten the park.
/// That is how an ASYNC source spells itself: a socket or a DDS listener
/// contributes no deadline and instead breaks the park by signalling the wake
/// primitive, so async and deadline sources compose without a second
/// mechanism.
pub type NextDeadlineFn = unsafe extern "C" fn(ctx: *mut core::ffi::c_void) -> u64;

/// Park until `deadline_us` from now, or until something signals, whichever
/// comes first.
///
/// Returns [`PARK_SIGNALLED`] (`0`) when woken by an event, [`PARK_EXPIRED`]
/// (`1`) when the deadline expired, [`PARK_YIELDED`] (`2`) when the slot did
/// not wait but handed the wait to its framework's scheduler, and a negative
/// value when this build cannot park at all.
///
/// The YIELDED answer is
/// how a tier that a framework schedules waits: a PX4 tier's slot arms its
/// work item's `ScheduleDelayed(deadline_us)` (or `ScheduleClear()` when the
/// bound is the caller's budget alone) and returns at once, and `spin_once`
/// then returns to the work queue instead of blocking. An arrival reaches the
/// sched task through `ScheduleNow()`. No executor API widens for it: the bound the
/// slot receives is the one every park receives.
///
/// A DEADLINE, not a duration, and that distinction is what makes bare metal
/// work: `nros-baremetal-common`'s own note says `wfi` with no pending
/// interrupt deadlocks, so a board must arm a timer compare BEFORE waiting.
/// A `sleep(duration)` seam cannot express that — the sleeper does not know
/// whether anyone armed an interrupt. A `ParkUntilFn` does, because the
/// deadline is exactly what the compare is armed to.
pub type ParkUntilFn = unsafe extern "C" fn(ctx: *mut core::ffi::c_void, deadline_us: u64) -> i8;

/// The wake half of a framework's park slot:
/// called after every signal of the executor's wake object, from the
/// signalling context. A framework whose tier is a scheduled item rather than
/// a parked thread (a PX4 work item) re-schedules the sched task here. Must be
/// thread-safe, non-blocking and O(1).
pub type WakeHookFn = unsafe extern "C" fn(ctx: *mut core::ffi::c_void);

/// [`ParkUntilFn`]: woken by an event (`NROS_PLATFORM_PARK_SIGNALLED`).
pub const PARK_SIGNALLED: i8 = 0;
/// [`ParkUntilFn`]: the deadline expired (`NROS_PLATFORM_PARK_EXPIRED`).
pub const PARK_EXPIRED: i8 = 1;
/// [`ParkUntilFn`]: the slot handed the wait to its framework's scheduler and
/// returned without waiting (`NROS_PLATFORM_PARK_YIELDED`); `spin_once`
/// returns without dispatching. See [`ParkUntilFn`].
pub const PARK_YIELDED: i8 = 2;

/// A registered deadline contributor.
#[derive(Clone, Copy)]
pub(crate) struct WakeSourceSlot {
    pub(crate) next: NextDeadlineFn,
    pub(crate) ctx: *mut core::ffi::c_void,
}

impl<'s> Executor<'s> {
    /// Construct a sched task's executor that **shares**
    /// a session opened once by the orchestration `main()`.
    ///
    /// In the per-sched-task execution model `main()` opens one RMW session, then
    /// spawns one RTOS task per priority sched task; each task calls this to get an
    /// [`Executor`] over the *same* session (the `Borrowed` session store — this
    /// executor neither owns nor closes it), registers its sched task's callback
    /// groups, and spins. Thin alias over [`ExecutorFfi::from_session_ptr`](crate::executor::ffi::ExecutorFfi::from_session_ptr).
    ///
    /// # Safety
    /// `session` must outlive every executor/task built from it (the
    /// orchestration `main()` holds it and never returns / WFIs), and must not
    /// be mutated except through these executors' spin calls.
    #[cfg(feature = "alloc")]
    pub unsafe fn open_with_session(session: *mut session::ConcreteSession) -> Executor<'static> {
        #[allow(unused_mut)]
        let mut exec = unsafe { Executor::<'static>::from_session_ptr(session) };
        // phase-436 — join the session's wake fan-out, so this sched task is woken
        // by its arrivals instead of sleeping out its whole bound.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        exec.install_wake_signal_on_primary();
        exec
    }

    /// phase-271 — per-sched-task borrowed-session constructor over caller-supplied,
    /// per-sched-task-sized `backing`. The sized counterpart to
    /// [`open_with_session`](Self::open_with_session): each RTOS sched task owns
    /// its own backing so sched tasks size independently.
    ///
    /// # Safety
    /// `session` obligations as in [`open_with_session`](Self::open_with_session);
    /// `backing`/`sizing` as in [`from_session_ptr_in`](Self::from_session_ptr_in).
    pub(crate) unsafe fn open_with_session_in(
        session: *mut session::ConcreteSession,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Self {
        #[allow(unused_mut)]
        let mut exec = unsafe { Self::from_session_ptr_in(session, backing, sizing) };
        // phase-436 — as `open_with_session`.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        exec.install_wake_signal_on_primary();
        exec
    }

    // Phase-573 W3 -- the `None` case below.
    /// Raw pointer to this executor's RMW session, for the per-sched-task model:
    /// the boot task opens the one session via [`Executor::open`] (the RMW
    /// session is a process-wide singleton — opening twice fails), then hands
    /// this pointer to each spawned sched task's
    /// [`Executor::open_with_session`]. The boot task's executor owns the
    /// session and outlives every borrower, so the pointer stays valid for the
    /// program's life.
    ///
    /// `None` when the session may not be shared: an owned session held inline
    /// because its own allocation failed. A pointer into the
    /// owner would be disabled by the owner's next write, so a sched task gets
    /// no session rather than a dangling one.
    ///
    /// # Safety
    /// The returned pointer aliases `self.session`. Callers must keep `self`
    /// alive (not dropped) for as long as any sched task executor uses the
    /// pointer, and must only touch the session through executor spin calls
    /// (the RMW backend serializes concurrent access through its own locks).
    pub fn session_ptr(&mut self) -> Option<*mut session::ConcreteSession> {
        let ptr = self.session.shareable_ptr()?;
        // phase-436 — the owner of an OWNED session claimed its wake fan-out
        // while this executor value could still move (inside `open*`). The
        // address handed out here is the one every sched task is opened over, so
        // the entry is keyed by it from now on.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let (true, Some(m)) = (self.session.is_owned(), self.wake_membership) {
            m.fanout().rekey(ptr as *mut core::ffi::c_void);
        }
        Some(ptr)
    }

    /// Opaque, `Send` form of [`session_ptr`](Self::session_ptr) — the per-sched-task
    /// model hands this to each spawned sched task (it can cross the RTOS task /
    /// thread boundary, which a bare `*mut` cannot). See [`SessionHandle`].
    ///
    /// # Safety
    /// Same contract as [`session_ptr`](Self::session_ptr): `self` (the session
    /// owner) must outlive every executor built from the handle. `None` where
    /// `session_ptr` is.
    pub fn session_handle(&mut self) -> Option<SessionHandle> {
        self.session_ptr().map(SessionHandle)
    }

    /// Open an [`Executor`] over the session a [`SessionHandle`] refers to (the
    /// `Borrowed` store — neither owns nor closes it). The sched-task counterpart
    /// to [`session_handle`](Self::session_handle).
    ///
    /// # Safety
    /// The handle's session must still be alive (its owning executor not moved
    /// or dropped); access only through executor spin calls.
    #[cfg(feature = "alloc")]
    pub unsafe fn open_with_session_handle(handle: SessionHandle) -> Executor<'static> {
        unsafe { Executor::<'static>::open_with_session(handle.0) }
    }

    /// phase-271 — sized counterpart to
    /// [`open_with_session_handle`](Self::open_with_session_handle) (per-sched-task
    /// backing).
    ///
    /// # Safety
    /// As [`open_with_session_handle`](Self::open_with_session_handle) +
    /// [`from_session_ptr_in`](Self::from_session_ptr_in).
    pub(crate) unsafe fn open_with_session_handle_in(
        handle: SessionHandle,
        backing: &'s mut [MaybeUninit<u64>],
        sizing: super::storage::ExecutorSizing,
    ) -> Self {
        unsafe { Self::open_with_session_in(handle.0, backing, sizing) }
    }

    /// issue 1571 — a SPAWNED sched task's executor over its slot of the entry's
    /// [`SchedTaskExecutorBacking`](super::SchedTaskExecutorBacking) — the road every
    /// board's `run_sched_tasks` takes for each sched task but the boot one.
    ///
    /// The slot's TYPE is the size: it is `ExecutorSizing::DEFAULT.u64_len()`
    /// words and this opens with `ExecutorSizing::DEFAULT`, so the pairing is
    /// exact by construction and lives here, once, rather than at five boards.
    /// [`open_with_session`](Self::open_with_session) is the heap twin this
    /// replaced on those roads.
    ///
    /// # Safety
    /// `session` obligations as in [`open_with_session`](Self::open_with_session).
    #[cfg(feature = "alloc")]
    pub(crate) unsafe fn open_with_session_slot(
        session: *mut session::ConcreteSession,
        slot: &'s mut super::SchedTaskExecutorBackingSlot,
    ) -> Self {
        unsafe {
            Self::open_with_session_in(
                session,
                &mut slot[..],
                super::storage::ExecutorSizing::DEFAULT,
            )
        }
    }

    /// issue 1571 — [`open_with_session_slot`](Self::open_with_session_slot)
    /// over a [`SessionHandle`], for the boards whose sched tasks carry one.
    ///
    /// # Safety
    /// As [`open_with_session_handle`](Self::open_with_session_handle).
    #[cfg(feature = "alloc")]
    pub(crate) unsafe fn open_with_session_handle_slot(
        handle: SessionHandle,
        slot: &'s mut super::SchedTaskExecutorBackingSlot,
    ) -> Self {
        unsafe { Self::open_with_session_slot(handle.0, slot) }
    }

    /// Set this sched task executor's active callback-group filter. The
    /// generated per-sched task calls this before registering nodes; afterwards
    /// only callbacks whose `.callback_group()` is in `groups` register here.
    /// An empty slice (or never calling it) leaves the wildcard — register all
    /// callbacks (the single-sched-task degenerate case + today's behaviour).
    pub fn set_active_groups(
        &mut self,
        groups: &[(&str, &str, &str)],
    ) -> Result<(), super::types::BindError> {
        // phase-409 — the table is CARVED and reused, so clear before refilling;
        // the old `Option<heapless::Vec>` got a fresh empty vector each call.
        self.active_groups.clear();
        if groups.is_empty() {
            self.active_groups_filtering = false;
            return Ok(());
        }
        for (name, ns, group) in groups {
            // issue 1172 — this used to be `if s.push_str(g).is_ok()`, which
            // DROPPED an oversized group name and left the sched task filtering on a
            // set that silently lacked it. It fails closed (the entity is never
            // created), so the symptom is a missing entity with nothing to read
            // that says why. Same contract as `declare_remap` below: too long,
            // or table full, is the caller's error.
            let key = super::storage::node_identity_hash(name, ns);
            let mut s = heapless::String::new();
            let why = if s.push_str(group).is_err() {
                Some(super::types::BindError::NameTooLong)
            } else if self.active_groups.push((key, s)).is_err() {
                Some(super::types::BindError::TableFull)
            } else {
                None
            };
            if let Some(why) = why {
                // FAIL CLOSED, and say so. Returning here with a PARTIAL table
                // would leave the sched task filtering on a subset — the same silent
                // narrowing, one step later. An empty table with filtering ON
                // accepts NOTHING (`group_filter_accepts` matches on an empty
                // slice), so the sched task registers no entities at all: visible in
                // behaviour, where a missing entry is not. The `Err` is for the
                // caller that can report it; the state is safe for the one that
                // cannot.
                self.active_groups.clear();
                self.active_groups_filtering = true;
                return Err(why);
            }
        }
        self.active_groups_filtering = true;
        Ok(())
    }

    /// The current callback-group filter, or `None` for the wildcard.
    fn active_group_filter(&self) -> Option<&[super::storage::ActiveGroup]> {
        self.active_groups_filtering
            .then(|| self.active_groups.as_slice())
    }

    /// Whether a callback in `group` should register in this
    /// executor under the current filter. The wildcard accepts everything.
    pub fn group_active(&self, node_name: &str, node_namespace: &str, group: &str) -> bool {
        group_filter_accepts(
            self.active_group_filter(),
            super::storage::node_identity_hash(node_name, node_namespace),
            group,
        )
    }

    /// Set the node name and namespace used for liveliness tokens.
    ///
    /// Called by `open()` to propagate config values. When the executor
    /// creates entities, these values are attached to the
    /// Phase 156 — record the primary session's backend identity
    /// (rmw name + locator) so `NodeBuilder::resolve_session_slot`
    /// can detect when a `.rmw(name)` matches the primary instead
    /// of opening a SECOND backend session against the same
    /// singleton (zenoh-pico's `g_session` is process-wide;
    /// opening twice fails). `Executor::open*` calls this
    /// automatically; the C surface (`rclc_executor_init`) calls
    /// it manually because it constructs via `from_session_ptr`
    /// which doesn't know the open metadata. Empty strings = "no
    /// primary identity tracked"; the cache check degrades to
    /// always-miss.
    pub(crate) fn set_primary_identity(&mut self, rmw_name: &str, locator: &str) {
        let (name, loc) = &mut *self.primary_identity;
        name.clear();
        let _ = name.push_str(rmw_name);
        loc.clear();
        let _ = loc.push_str(locator);
    }

    /// `TopicInfo`/`ServiceInfo` so the zenoh backend can declare liveliness.
    /// Set the ROS domain for entities this executor declares.
    ///
    /// For bindings that build an executor from an existing session
    /// (`from_session_ptr_in`), where no `ExecutorConfig` is available and the
    /// domain would otherwise stay at its 0 floor.
    pub fn set_domain_id(&mut self, domain_id: u32) {
        self.domain_id = domain_id;
    }

    /// The ROS domain this executor declares entities on.
    pub fn domain_id(&self) -> u32 {
        self.domain_id
    }

    /// RFC-0128 D8 (phase-554 W3) -- the node an entity is announced under,
    /// as `(name, namespace, session index)`.
    ///
    /// `Some(id)` is that node. `None` -- an entity created on the executor
    /// rather than on a node -- belongs to the image's PRIMARY node, the first
    /// declared one (`NodeId::PRIMARY`, the rule executor-level parameters
    /// already follow), so nothing is announced under the executor's own
    /// label. Only an image that declares no node at all (a direct-API image)
    /// keeps the executor identity, which is then its one node.
    ///
    /// The ONE spelling of this rule: seven registration sites each carried a
    /// copy that fell back to the executor label instead.
    pub(crate) fn entity_identity(
        &self,
        node_id: Option<super::node_record::NodeId>,
    ) -> Result<(heapless::String<64>, heapless::String<64>, u8), NodeError> {
        let id = node_id
            .or_else(|| (!self.nodes.is_empty()).then_some(super::node_record::NodeId::PRIMARY));
        match id {
            Some(id) => {
                let r = self
                    .nodes
                    .get(id.index())
                    .ok_or(NodeError::InvalidSchedContextBinding)?;
                Ok((r.name.clone(), r.namespace.clone(), r.session_idx))
            }
            // An image with no declared node: the executor's identity is its one
            // node, so the environment rung (issue 2739) answers for it here,
            // including the once-per-process notice when the name is ignored.
            None => {
                let r =
                    super::env_identity::apply(self.node_name.as_str(), self.namespace.as_str());
                let mut name = heapless::String::<64>::new();
                name.push_str(r.name).map_err(|_| NodeError::NameTooLong)?;
                let mut ns = heapless::String::<64>::new();
                ns.push_str(r.namespace)
                    .map_err(|_| NodeError::NameTooLong)?;
                Ok((name, ns, 0u8))
            }
        }
    }

    // RFC-0128 D8 (phase-554 W3 slice B).
    /// Run `hook` once this image's
    /// primary node exists: now, if a node is already registered, otherwise
    /// the moment `NodeId::PRIMARY` is (`NodeBuilder::build`). The hook opens
    /// an executor-level entity, so it lands on that node through
    /// `entity_identity` rather than on the executor's own label.
    ///
    /// A failure is the REGISTRATION's failure: returned here when the node
    /// exists, or from the `build()` that registers the primary node, which
    /// then leaves no node behind. Never logged and dropped.
    ///
    /// # Safety
    /// `ctx` must stay valid until the hook has run or this executor is
    /// dropped.
    pub unsafe fn open_on_primary_node(
        &mut self,
        hook: PrimaryNodeHook,
        ctx: *mut core::ffi::c_void,
        arg: u32,
    ) -> Result<(), NodeError> {
        if self.nodes.is_empty() {
            self.primary_node_hook = Some((hook, ctx as usize, arg));
            return Ok(());
        }
        // SAFETY: forwarded from this fn's contract.
        unsafe { hook(ctx, arg, self) }
    }

    /// The outcome of opening an executor-level entity the image can RUN
    /// WITHOUT (the `/diagnostics` reporter), for an [`Self::open_on_primary_node`]
    /// hook to return: `Ok(Some(entity))`, `Ok(None)` when the backend cannot
    /// carry the entity's TYPE, or the error itself for anything else.
    ///
    /// `Unsupported` is the one answer that does not fail the registration.
    /// It is a property of the build (a DDS backend with no type descriptor
    /// linked for the type), so the node would fail on every boot over a
    /// channel it can live without. Any other failure (a full table, a lost
    /// session) still fails the primary node's registration, loudly. The
    /// caller logs the `Ok(None)`, because only it knows what the image loses.
    pub fn optional_executor_entity<T>(
        opened: Result<T, NodeError>,
    ) -> Result<Option<T>, NodeError> {
        match opened {
            Ok(entity) => Ok(Some(entity)),
            Err(NodeError::Transport(TransportError::Unsupported)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether an executor-level open still waits for the primary node.
    pub fn primary_node_open_pending(&self) -> bool {
        self.primary_node_hook.is_some()
    }

    /// The node table's half of [`Self::open_on_primary_node`]: called right
    /// after `NodeId::PRIMARY` is pushed.
    pub(crate) fn run_primary_node_hook(&mut self) -> Result<(), NodeError> {
        let Some((hook, ctx, arg)) = self.primary_node_hook.take() else {
            return Ok(());
        };
        // SAFETY: `open_on_primary_node`'s contract -- `ctx` is valid until
        // the hook has run.
        unsafe { hook(ctx as *mut core::ffi::c_void, arg, self) }
    }

    /// TEMPORARY -- phase-554 W3 slice C deletes this. A zero-node image (a
    /// direct-API image that registers no node) never reaches
    /// `run_primary_node_hook`, and it published its `/diagnostics` under the
    /// executor's configured name before slice B. Losing that silently would
    /// be a regression, so at the first spin, if an open still waits and no
    /// node was ever registered, it runs here, under that name
    /// (`entity_identity(None)` with no nodes). Slice C makes the configured
    /// name the image's one node, after which the hook always fires at
    /// registration and this path goes.
    ///
    /// A failure is returned from the spin, never logged.
    pub(crate) fn open_pending_on_configured_name(&mut self) -> Result<(), NodeError> {
        if !self.nodes.is_empty() {
            return Ok(());
        }
        self.run_primary_node_hook()
    }

    // RFC-0128 D8.
    /// Open a raw publisher for an executor-level entity, on
    /// the node `entity_identity` gives `None`: the primary node, or
    /// the configured name in an image with no node. The `/diagnostics`
    /// reporter's publisher, which used to be a session publisher with no node
    /// at all.
    ///
    /// `domain_id` is the caller's: a Rust entry passes the executor's own,
    /// and the C++ context keeps its domain beside the executor.
    pub fn create_executor_publisher(
        &mut self,
        topic: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        domain_id: u32,
    ) -> Result<<session::ConcreteSession as nros_rmw::Session>::PublisherHandle, NodeError> {
        let (node_name, ns, session_idx) = self.entity_identity(None)?;
        let mut info = TopicInfo::new(topic, type_name, type_hash)
            .with_domain(domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            info = info.with_node_name(&node_name);
        }
        let session = self
            .session_at_mut(session_idx)
            .ok_or(NodeError::BackendMismatch)?;
        session
            .create_publisher(&info, qos)
            .map_err(NodeError::Transport)
    }

    pub fn set_node_identity(&mut self, node_name: &str, namespace: &str) {
        self.node_name.clear();
        let _ = self.node_name.push_str(node_name);
        if !namespace.is_empty() {
            self.namespace.clear();
            let _ = self.namespace.push_str(namespace);
        }
    }

    // =========================================================================
    // Phase 305 W3 (issue 0255) — per-node launch remap table
    // =========================================================================

    /// Record one launch `<remap from= to=/>` rule for the node identified by
    /// `(node_name, namespace)`. Rules are matched in declaration order (first
    /// wins) by [`Self::resolve_entity_name_for`]. Errors when a string
    /// overflows its slot or the table is at `MAX_REMAPS` — callers surface
    /// this rather than silently dropping a routing rule.
    ///
    /// **This declares an AUTHORITATIVE rule.** Declaration order settles
    /// which of two launch rules for one name wins; it is not how an argv rule
    /// is ranked against a launch rule. The `--ros-args` rules share this table
    /// but are tagged as the fallback sched task, and resolution reads both sched tasks
    /// through [`crate::names::resolve_name_layered`] — so an argv rule
    /// installed BEFORE a launch rule still loses to it.
    ///
    /// A GENERATED entry no longer calls this: its launch rules
    /// are the flash table ([`super::launch_remap::set_launch_remaps`]). This
    /// writes the RUNTIME table, for hand-written callers; on bare metal that
    /// table is 0 slots by default and the call is refused by name
    /// ([`RemapRefused::NoRuntimeTable`]).
    pub fn declare_remap(
        &mut self,
        node_name: &str,
        namespace: &str,
        from: &str,
        to: &str,
    ) -> Result<(), RemapRefused> {
        if self.remap_table.is_empty() {
            return Err(RemapRefused::NoRuntimeTable);
        }
        let mut rule = RemapRule {
            node_name: heapless::String::new(),
            namespace: heapless::String::new(),
            from: heapless::String::new(),
            to: heapless::String::new(),
            tier: RemapTier::Launch,
        };
        let too_long = |_| RemapRefused::TooLong;
        rule.node_name.push_str(node_name).map_err(too_long)?;
        let ns = nros_rmw::canonical_namespace(namespace);
        rule.namespace.push_str(ns).map_err(too_long)?;
        rule.from.push_str(from).map_err(too_long)?;
        rule.to.push_str(to).map_err(too_long)?;
        // Same contract as the `heapless::Vec::push` this replaces: full table
        // is an error the caller surfaces, never a silently dropped rule.
        let slot = self
            .remap_table
            .get_mut(self.remap_len)
            .ok_or(RemapRefused::TableFull)?;
        *slot = Some(rule);
        self.remap_len += 1;
        Ok(())
    }

    /// Resolve a source-level entity name for the node identified by
    /// `(node_name, namespace)`: ROS 2 name expansion (`~`/relative → FQN)
    /// plus this node's declared remap rules (exact-FQN match, first rule
    /// wins). Nodes with no rules still get expansion. Errors on an
    /// unexpandable name (see `crate::names::expand_name`).
    ///
    /// Two tiers, through [`crate::names::resolve_name_layered`]: the rules
    /// [`Self::declare_remap`] recorded for this node are AUTHORITATIVE (the
    /// generated entry declares the launch projection there), and the
    /// `--ros-args` rules `crate::ros_args::install_argv_remaps` put in the
    /// same table are the FALLBACK, consulted only when no launch rule
    /// matched. rcl does the same with its local and global arguments
    /// (`rcl_remap_topic_name`, Humble `rcl/remap.h`).
    #[allow(clippy::result_unit_err)]
    pub fn resolve_entity_name_for(
        &self,
        node_name: &str,
        namespace: &str,
        source: &str,
    ) -> Result<crate::names::ResolvedName, ()> {
        let ns = nros_rmw::canonical_namespace(namespace);
        self.remap_view().resolve(source, node_name, ns)
    }

    /// Give this executor its own launch remap table instead of
    /// the image's ([`super::launch_remap::set_launch_remaps`]). A borrow of
    /// `.rodata`; nothing is copied.
    pub fn set_launch_remaps(&mut self, table: &'static [super::launch_remap::LaunchRemap]) {
        self.launch_remaps = Some(table);
    }

    /// Both remap sources this executor resolves through: the launch table
    /// (flash) and the runtime table (RAM).
    pub(crate) fn remap_view(&self) -> RemapView<'_> {
        RemapView {
            launch: self
                .launch_remaps
                .unwrap_or_else(super::launch_remap::launch_remaps),
            runtime: &self.remap_table[..self.remap_len],
        }
    }

    // RFC-0128 D8 (phase-554 W3 slice B).
    /// [`Self::resolve_entity_name_for`]
    /// against the node the entity is REGISTERED on, as
    /// `entity_identity` gives it: `Some(id)` is that node, `None` the
    /// primary node (or, in an image with no node, the configured name). The
    /// one rule both remap resolution and announcement follow, so a name is
    /// never resolved against one node and announced under another.
    #[allow(clippy::result_unit_err)]
    pub fn resolve_entity_name_on(
        &self,
        node_id: Option<super::node_record::NodeId>,
        source: &str,
    ) -> Result<crate::names::ResolvedName, ()> {
        let (node_name, ns, _) = self.entity_identity(node_id).map_err(|_| ())?;
        self.resolve_entity_name_for(node_name.as_str(), ns.as_str(), source)
    }

    /// [`Self::resolve_entity_name_for`] against the executor's CURRENT node
    /// identity (`set_node_identity`). The registration sites use
    /// [`Self::resolve_entity_name_on`], which names the entity's node rather
    /// than whichever identity was set last.
    #[allow(clippy::result_unit_err)]
    pub fn resolve_entity_name(&self, source: &str) -> Result<crate::names::ResolvedName, ()> {
        self.resolve_entity_name_for(self.node_name.as_str(), self.namespace.as_str(), source)
    }

    // =========================================================================
    // Phase 272 (RFC-0047) — node-name → sched-context table
    // =========================================================================

    /// Seed a config-resolved sched task binding by `(name, namespace)` before the
    /// node is built. `NodeBuilder::build` consults this table when no
    /// explicit `.sched()` override is given — the table entry then wins over
    /// the `SchedContextId(0)` default (precedence: explicit > table > 0).
    ///
    /// Call BEFORE `node_builder(name).build()`. An existing entry for the
    /// same `(name, namespace)` key is overwritten (last-write wins). Overflow
    /// past `MAX_NODES` is an `Err`, never a dropped binding. An
    /// empty `namespace` is normalised
    /// to `"/"` to match what `NodeBuilder::build` computes for a root-NS node.
    pub fn bind_node_name_sched(
        &mut self,
        name: &str,
        namespace: &str,
        sc: super::sched_context::SchedContextId,
    ) -> Result<(), super::types::BindError> {
        let norm_ns = nros_rmw::canonical_namespace(namespace);
        // Overwrite if there is already an entry for this (name, ns) pair.
        for entry in self.node_sched_table.iter_mut() {
            if entry.0.as_str() == name && entry.1.as_str() == norm_ns {
                entry.2 = sc;
                return Ok(());
            }
        }
        self.push_node_entry(name, norm_ns, sc, 0)
    }

    /// Seed the contract rank of the node
    /// `(name, namespace)` before it is built: 0 is the most urgent, as codegen
    /// normalises the derivation's ranks. Every callback the node registers
    /// then dispatches at that rank inside its sched context's bucket
    /// ([`Priority::dispatch_level`](super::sched_context::Priority::dispatch_level)),
    /// except in a callback group that seeds its own
    /// ([`Self::bind_group_rank`]). A node with no seeded rank holds 0.
    ///
    /// Shares the node-name table with [`Self::bind_node_name_sched`]: one entry
    /// per node carries both, so neither call disturbs the other's half. Same
    /// error contract: a binding that does not fit is refused, never dropped.
    pub fn bind_node_rank(
        &mut self,
        name: &str,
        namespace: &str,
        rank: u8,
    ) -> Result<(), super::types::BindError> {
        let norm_ns = nros_rmw::canonical_namespace(namespace);
        for entry in self.node_sched_table.iter_mut() {
            if entry.0.as_str() == name && entry.1.as_str() == norm_ns {
                entry.3 = rank;
                return Ok(());
            }
        }
        self.push_node_entry(name, norm_ns, super::sched_context::SchedContextId(0), rank)
    }

    /// The rank seeded for `(name, namespace)` by [`Self::bind_node_rank`], 0
    /// when none was.
    pub(super) fn lookup_node_rank(&self, name: &str, namespace: &str) -> u8 {
        self.node_sched_table
            .iter()
            .find(|e| e.0.as_str() == name && nros_rmw::same_namespace(e.1.as_str(), namespace))
            .map_or(0, |e| e.3)
    }

    /// A new node-name table entry.
    fn push_node_entry(
        &mut self,
        name: &str,
        norm_ns: &str,
        sc: super::sched_context::SchedContextId,
        rank: u8,
    ) -> Result<(), super::types::BindError> {
        // New entry. Too long, or table full, is an ERROR the caller surfaces
        // — never a dropped binding. A binding that vanishes leaves the node on
        // the wrong sched context with nothing to read that says so.
        let mut name_s = heapless::String::<64>::new();
        let mut ns_s = heapless::String::<64>::new();
        name_s
            .push_str(name)
            .map_err(|_| super::types::BindError::NameTooLong)?;
        ns_s.push_str(norm_ns)
            .map_err(|_| super::types::BindError::NameTooLong)?;
        self.node_sched_table
            .push((name_s, ns_s, sc, rank))
            .map_err(|_| super::types::BindError::TableFull)?;
        Ok(())
    }

    /// Look up the seeded sched-context for `(name, namespace)`. Returns
    /// `None` when the table has no entry for this pair (unseed → default 0).
    /// `pub(super)` — visible only within the `executor` module (sibling
    /// `node_record` calls it from `NodeBuilder::build`).
    pub(super) fn lookup_node_sched(
        &self,
        name: &str,
        namespace: &str,
    ) -> Option<super::sched_context::SchedContextId> {
        for entry in self.node_sched_table.iter() {
            if entry.0.as_str() == name && nros_rmw::same_namespace(entry.1.as_str(), namespace) {
                return Some(entry.2);
            }
        }
        None
    }

    // =========================================================================
    // Phase 273 (RFC-0047) — per-callback-group → sched-context table
    // =========================================================================

    /// Seed a config-resolved sched task binding by `(name, namespace, group)`
    /// for the group's entities. `apply_node_default_sched` consults this
    /// table first (group table > node default > `SchedContextId(0)`) when an
    /// entity of the group registers.
    ///
    /// Call BEFORE entity creation to seed. Called after some of the group's
    /// entities registered, it also moves every one of them to `sc`, together:
    /// a whole group may change level, one member alone may not (see
    /// [`Self::bind_handle_to_sched_context`]). An `sc` that names no sched
    /// context moves nothing, as at registration. An existing entry for the
    /// same `(name, namespace, group)` key is overwritten (last-write wins).
    /// Overflow past `MAX_CBS` is an `Err`, never a dropped binding. An empty
    /// `namespace` is normalised to `"/"` to match `NodeBuilder::build`.
    /// Mirror of `bind_node_name_sched`.
    pub fn bind_group_sched(
        &mut self,
        name: &str,
        namespace: &str,
        group: &str,
        sc: super::sched_context::SchedContextId,
    ) -> Result<(), super::types::BindError> {
        let i = self.group_entry(name, namespace, group)?;
        self.group_sched_table[i].3 = Some(sc);
        let sc_idx = sc.0 as usize;
        if sc_idx < self.sched_contexts.len() && self.sched_contexts[sc_idx].is_some() {
            let gid = Self::group_id_of_entry(i);
            for slot in 0..self.entries.len() {
                if self.in_named_group(slot, gid) {
                    self.sched_context_bindings[slot] = sc;
                }
            }
        }
        Ok(())
    }

    /// Seed the contract rank of the callback group `(name, namespace,
    /// group)`: every callback the group registers dispatches at `rank` (0 is
    /// the most urgent) inside its sched context's bucket. A group with no
    /// seeded rank takes its node's ([`Self::bind_node_rank`]), which is also
    /// the rank of the node's default group.
    ///
    /// A mutually exclusive group runs on one level, so this is the unit a
    /// per-callback rank can actually be bound at: the group's rank is the
    /// most urgent rank among its members.
    ///
    /// Called after some of the group's entities registered, it also moves
    /// every one of them to `rank`, together (a single member is moved with
    /// [`Self::bind_callback_rank`], which refuses to split its group). Same
    /// table and error contract as [`Self::bind_group_sched`].
    pub fn bind_group_rank(
        &mut self,
        name: &str,
        namespace: &str,
        group: &str,
        rank: u8,
    ) -> Result<(), super::types::BindError> {
        let i = self.group_entry(name, namespace, group)?;
        self.group_sched_table[i].4 = Some(rank);
        let gid = Self::group_id_of_entry(i);
        for slot in 0..self.entries.len() {
            if self.in_named_group(slot, gid) {
                self.slot_tags[slot].rank = rank;
            }
        }
        Ok(())
    }

    /// The group table's entry for `(name, namespace, group)`, made when there
    /// is none (with no binding seeded). The table both seeds group bindings
    /// and interns the group names registered entities carry.
    fn group_entry(
        &mut self,
        name: &str,
        namespace: &str,
        group: &str,
    ) -> Result<usize, super::types::BindError> {
        let found = self.group_sched_table.iter().position(|e| {
            e.0.as_str() == name
                && nros_rmw::same_namespace(e.1.as_str(), namespace)
                && e.2.as_str() == group
        });
        if let Some(i) = found {
            return Ok(i);
        }
        let norm_ns = nros_rmw::canonical_namespace(namespace);
        // Same contract as the node-name table: too long, or table full, is an
        // ERROR the caller surfaces, never a dropped binding.
        let mut name_s = heapless::String::<64>::new();
        let mut ns_s = heapless::String::<64>::new();
        let mut grp_s = heapless::String::<32>::new();
        name_s
            .push_str(name)
            .map_err(|_| super::types::BindError::NameTooLong)?;
        ns_s.push_str(norm_ns)
            .map_err(|_| super::types::BindError::NameTooLong)?;
        grp_s
            .push_str(group)
            .map_err(|_| super::types::BindError::NameTooLong)?;
        self.group_sched_table
            .push((name_s, ns_s, grp_s, None, None))
            .map_err(|_| super::types::BindError::TableFull)?;
        Ok(self.group_sched_table.len() - 1)
    }

    /// The `SlotTag::group` id of group-table entry `i` (ids start at 1; 0 is
    /// the node's default group). The table holds at most `MAX_CBS <= 64`
    /// entries, so the id fits.
    fn group_id_of_entry(i: usize) -> u8 {
        u8::try_from(i + 1).unwrap_or(u8::MAX)
    }

    /// Whether `slot` holds a live entity of the NAMED group `gid`.
    fn in_named_group(&self, slot: usize, gid: u8) -> bool {
        gid != super::types::SlotTag::DEFAULT_GROUP
            && self.entries.get(slot).is_some_and(|e| e.is_some())
            && self.slot_tags.get(slot).is_some_and(|t| {
                t.group_node != super::types::SlotTag::NO_GROUP_NODE && t.group == gid
            })
    }

    // =========================================================================
    // Phase 110.B — SchedContext API
    // =========================================================================

    /// Identifier of the auto-created default `Fifo`-class scheduling
    /// context. Every callback registered without an explicit
    /// [`Self::bind_handle_to_sched_context`] binds to this SC.
    pub fn default_sched_context_id(&self) -> super::sched_context::SchedContextId {
        super::sched_context::SchedContextId(0)
    }

    /// Register a new scheduling context. Returns a [`SchedContextId`](crate::executor::sched_context::SchedContextId)
    /// callers pass to [`Self::bind_handle_to_sched_context`] to attach
    /// callbacks.
    pub fn create_sched_context(
        &mut self,
        sc: super::sched_context::SchedContext,
    ) -> Result<super::sched_context::SchedContextId, NodeError> {
        // Slot 0 is reserved for the default Fifo SC; search 1..MAX_SC.
        for (i, slot) in self.sched_contexts.iter_mut().enumerate().skip(1) {
            if slot.is_none() {
                *slot = Some(sc);
                // Phase 110.E — Sporadic-class SCs get a sibling
                // `SporadicState` entry that the spin_once dispatch
                // path consults each cycle to refill the budget at
                // period boundaries and skip dispatch when budget
                // is exhausted.
                if matches!(sc.class, super::sched_context::SchedClass::Sporadic) {
                    let budget = sc.budget_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX);
                    let period = sc.period_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX);
                    self.sporadic_states[i] =
                        Some(super::sched_context::SporadicState::new(budget, period));
                }
                return Ok(super::sched_context::SchedContextId(i as u8));
            }
        }
        Err(NodeError::NoSchedContextSlot)
    }

    /// Wall-clock µs since the UNIX epoch, when this
    /// target has an epoch source (config `epoch_us`, defaulted from
    /// `SystemTime` on hosted configs). `None` = no wall clock; age
    /// monitors must not have been baked (the emitter refuses).
    pub fn epoch_now_us(&self) -> Option<u64> {
        self.epoch_us_fn.map(|f| f())
    }

    /// Install the baked contract-monitor table. Call
    /// BEFORE entity creation so `create_publisher` can attach each
    /// contracted endpoint's counter cell. Mirrors `set_qos_overrides`:
    /// `&'static`, codegen-baked, empty by default.
    ///
    /// The executor watches at most
    /// [`MAX_MONITORS`](super::monitor::MAX_MONITORS) rows
    /// (`NROS_EXECUTOR_MAX_MONITORS`). A generated entry cannot reach this with
    /// more: its table carries a compile-time assertion that names the knob,
    /// and the C++ installer refuses at runtime. A hand-written longer table is
    /// a debug-build panic naming the knob, because in release the spin loop
    /// would inspect only the first `MAX_MONITORS` and leave the rest silently
    /// unwatched.
    pub fn set_monitor_table(&mut self, table: &'static [super::monitor::MonitorSpec]) {
        if let Err(full) = super::monitor::check_table_capacity(table.len(), 0)
            && cfg!(debug_assertions)
        {
            panic!("set_monitor_table: {full}");
        }
        self.monitor_table = table;
    }

    /// Install BOTH baked monitor tables, or neither.
    ///
    /// The refusing installer: a table longer than this executor watches
    /// (`MAX_MONITORS` / `MAX_AGE_MONITORS`) is `Err`, and its `Display` names
    /// the knob to raise, before anything is installed. Nothing is truncated:
    /// the spin loop inspects only the first `MAX_*` specs, so accepting a
    /// longer table would boot with its tail silently unwatched. The C ABI's
    /// `nros_cpp_install_monitors` refuses on the same check.
    pub fn try_set_monitor_tables(
        &mut self,
        table: &'static [super::monitor::MonitorSpec],
        ages: &'static [super::monitor::AgeMonitorSpec],
    ) -> Result<(), super::monitor::MonitorTableFull> {
        super::monitor::check_table_capacity(table.len(), ages.len())?;
        self.monitor_table = table;
        self.age_table = ages;
        Ok(())
    }

    /// The installed monitor table (empty unless the entry set one).
    #[must_use]
    pub fn monitor_table(&self) -> &'static [super::monitor::MonitorSpec] {
        self.monitor_table
    }

    /// Issue 1676 — the counter cell a publisher on `topic_name` bumps, by
    /// exact topic match against the installed table (`None` = uncontracted).
    pub(crate) fn publisher_monitor_cell(
        &self,
        topic_name: &str,
    ) -> Option<&'static super::monitor::PubMonitorCell> {
        self.monitor_table
            .iter()
            .find(|m| m.topic == topic_name)
            .map(|m| m.cell)
    }

    /// W3b.5 — install the baked subscriber age-contract table. Call
    /// BEFORE entity creation so `create_subscription` can attach each
    /// contracted endpoint's age cell (needs an epoch source — see
    /// `ExecutorConfig::epoch_us`; without one the take path records
    /// nothing and age monitors stay silent).
    ///
    /// At most
    /// [`MAX_AGE_MONITORS`](super::monitor::MAX_AGE_MONITORS) rows
    /// (`NROS_EXECUTOR_MAX_AGE_MONITORS`), on the same terms as
    /// [`Self::set_monitor_table`].
    pub fn set_age_table(&mut self, table: &'static [super::monitor::AgeMonitorSpec]) {
        if let Err(full) = super::monitor::check_table_capacity(0, table.len())
            && cfg!(debug_assertions)
        {
            panic!("set_age_table: {full}");
        }
        self.age_table = table;
    }

    /// The installed age table (empty unless the entry set one).
    #[must_use]
    pub fn age_table(&self) -> &'static [super::monitor::AgeMonitorSpec] {
        self.age_table
    }

    /// Install the baked hazard table. Each row's guards name
    /// rows of the tables [`Self::set_monitor_table`] and
    /// [`Self::set_age_table`] install, so install those first; a guard whose
    /// row is absent never faults. The observer runs after the monitor rows on
    /// every monitor tick and reports `hazard-detected`, `hazard-reaction` and
    /// `hazard-recovered` on the same drain.
    pub fn set_hazard_table(&mut self, table: &'static [super::monitor::HazardSpec]) {
        self.hazard_table = table;
    }

    /// Install the contract's mode variants of the two monitor
    /// tables; entry `i` is mode `i`, and entry 0 must be the base tables
    /// already installed. A switch is asked for with
    /// [`super::monitor::request_mode`] and applied at the next spin.
    ///
    /// # Errors
    ///
    /// [`super::monitor::ModeTablesMismatch`] when an entry's tables are not the base's
    /// length: a variant shares the base's cells and the per-row monitor
    /// state by index, so a variant of another length would judge one row
    /// by another's requirement. Nothing is installed.
    pub fn set_mode_tables(
        &mut self,
        modes: &'static [super::monitor::ModeTables],
    ) -> Result<(), super::monitor::ModeTablesMismatch> {
        for (id, m) in modes.iter().enumerate() {
            if m.monitors.len() != self.monitor_table.len() || m.ages.len() != self.age_table.len()
            {
                return Err(super::monitor::ModeTablesMismatch {
                    mode: id as u16,
                    monitors: (m.monitors.len(), self.monitor_table.len()),
                    ages: (m.ages.len(), self.age_table.len()),
                    missing_sc: None,
                });
            }
            if let Some(d) = m
                .deadlines
                .iter()
                .find(|d| !matches!(self.sched_contexts.get(usize::from(d.sc)), Some(Some(_))))
            {
                return Err(super::monitor::ModeTablesMismatch {
                    mode: id as u16,
                    monitors: (m.monitors.len(), self.monitor_table.len()),
                    ages: (m.ages.len(), self.age_table.len()),
                    missing_sc: Some(d.sc),
                });
            }
        }
        self.mode_tables = modes;
        Ok(())
    }

    /// The mode whose tables this executor judges by (0 = the base).
    #[must_use]
    pub fn current_mode(&self) -> u16 {
        self.mode_applied
    }

    /// phase-462 W4 -- once per spin, before any rule runs: enter the mode the
    /// application asked for, if this executor has tables for it.
    fn update_mode(&mut self, now_us: Option<u64>) {
        if self.mode_tables.is_empty() {
            return;
        }
        // phase-462 W4c -- a request seen now arrived after the previous
        // check, so this gap bounds how long it waited.
        let now_ms = now_us.map(|us| (us / 1_000) as u32);
        let waited_ms = match (now_ms, self.mode_checked_ms) {
            (Some(now), Some(prev)) => Some(now.wrapping_sub(prev)),
            _ => None,
        };
        self.mode_checked_ms = now_ms;
        let want = super::monitor::requested_mode();
        if want == self.mode_seen {
            return;
        }
        self.mode_seen = want;
        match self.mode_tables.get(usize::from(want)) {
            Some(t) => {
                self.monitor_table = t.monitors;
                self.age_table = t.ages;
                for d in t.deadlines {
                    if let Some(Some(sc)) = self.sched_contexts.get_mut(usize::from(d.sc)) {
                        sc.deadline_us = super::sched_context::OptUs::from_us(d.deadline_us);
                    }
                }
                if let Some(v) = super::monitor::check_mode_switch(t, waited_ms) {
                    self.violations.record(v);
                }
                self.mode_applied = want;
                nros_log::log_info!(
                    nros_log::get_logger("nros"),
                    "contract mode {} entered",
                    want
                );
            }
            None => nros_log::log_warn!(
                nros_log::get_logger("nros"),
                "contract mode {} requested, but this executor bakes {} mode table(s); \
                 staying in mode {}",
                want,
                self.mode_tables.len(),
                self.mode_applied
            ),
        }
    }

    /// The installed hazard table (empty unless the entry set one).
    #[must_use]
    pub fn hazard_table(&self) -> &'static [super::monitor::HazardSpec] {
        self.hazard_table
    }

    /// W3b.5 — override the wall-clock (epoch µs) source age monitors take
    /// message stamps against. Hosted builds default to `SystemTime`; a
    /// board with a synced RTC installs its own here (or via
    /// `ExecutorConfig::epoch_us`). Call BEFORE entity creation — the age
    /// hook captures this at `create_subscription` time.
    pub fn set_epoch_clock(&mut self, epoch_us: fn() -> u64) {
        self.epoch_us_fn = Some(epoch_us);
    }

    /// W3b.5 — resolve a subscription's age hook at registration time:
    /// exact topic match against the baked age table, only for stamped
    /// types (`M::STAMP_OFFSET`). Issue 2215: with no epoch source the hook
    /// still records the stamped take (the silence rule's evidence), and the
    /// age is judged only once an epoch is installed.
    fn age_lookup<M: RosMessage>(&self, topic: &str) -> Option<super::arena::AgeMon> {
        M::STAMP_OFFSET?;
        self.age_table
            .iter()
            .find(|a| a.topic == topic)
            .map(|a| (a.cell, self.epoch_us_fn))
    }

    /// The maximum age `topic`'s contract states for its subscriber, if its
    /// age row states one. A validated subscription that states no bound of
    /// its own judges each sample by this one, so a contracted endpoint
    /// refuses per frame what its monitor reports per window.
    #[cfg(feature = "safety-e2e")]
    pub(crate) fn contract_max_age(&self, topic: &str) -> Option<u32> {
        self.age_table
            .iter()
            .find(|a| a.topic == topic && a.max_age_ms != 0)
            .map(|a| a.max_age_ms)
    }

    /// Bind a C/C++ callback subscription to its topic's
    /// contracted age row, so its stamped takes feed the silence rule (and,
    /// with an epoch source, the age rule) as the Rust typed paths' do.
    /// `stamp_offset` is the CDR byte offset of the type's `stamp.sec`
    /// (encapsulation header included; the C++ message type states it as
    /// `STAMP_OFFSET`). Returns `true` when a row was bound; `false` when the
    /// topic has no age row or `handle` is not a C callback subscription,
    /// which is not an error: such a subscription has nothing to feed.
    pub fn bind_raw_subscription_stamp(
        &mut self,
        handle: HandleId,
        topic: &str,
        stamp_offset: u16,
    ) -> bool {
        let Some(row) = self.age_table.iter().find(|a| a.topic == topic) else {
            return false;
        };
        let mon = Some(super::arena::RawAgeMon {
            cell: row.cell,
            epoch: self.epoch_us_fn,
            stamp_offset,
        });
        let i = self.live_slot(handle);
        let Some(meta) = self.entries.get(i).and_then(|m| m.as_ref()) else {
            return false;
        };
        let offset = meta.offset;
        type TryProcess = unsafe fn(*mut u8, u64, u8) -> Result<bool, TransportError>;
        let inplace = core::ptr::fn_addr_eq(
            meta.try_process,
            super::arena::sub_inplace_raw_c_try_process as TryProcess,
        );
        let buffered = core::ptr::fn_addr_eq(
            meta.try_process,
            super::arena::sub_buffered_raw_c_try_process as TryProcess,
        );
        // SAFETY: the entry at `offset` was written by
        // `add_arena_subscription_c_callback_with_capture` as the type its
        // `try_process` names, which is what the two tests above select on.
        unsafe {
            let ptr = (self.arena.as_mut_ptr() as *mut u8).add(offset);
            if inplace {
                (*(ptr as *mut super::arena::SubInplaceRawCEntry)).age_mon = mon;
            } else if buffered {
                (*(ptr as *mut SubBufferedRawCEntry)).age_mon = mon;
            } else {
                return false;
            }
        }
        true
    }

    /// W3b.5 — install the `DeadlineAction::Fault` hook. Without one a
    /// fault-class deadline miss panics (watchdog-visible stop on
    /// embedded targets).
    /// Plan one `spin_once` against the caller's intended cadence, and return
    /// the park budget in microseconds.
    ///
    /// phase-474 I11 -- two cases:
    ///
    /// * **No declared cadence, non-zero timeout** (the generated entries'
    ///   `spin_once(10)` loop, `spin`, `spin_period`): the timeout is the
    ///   period and the loop runs on an absolute RELEASE GRID. The budget is
    ///   the time to the next grid point, not a whole period from now, so the
    ///   previous spin's work no longer pushes every later release back. A
    ///   loop that comes back after its next point was due is released at
    ///   once, late by the difference; one that comes back a whole period or
    ///   more after it is released once for the LATEST due point and the
    ///   older ones are skipped and counted -- the timer `Skip` policy, never
    ///   a burst. Lateness is judged at the release (`record_grid_release`).
    ///   A change of timeout re-anchors the grid at this entry.
    /// * **A declared cadence** (`set_spin_nominal_us`, the tier loops that
    ///   sleep between spins themselves): unchanged. Late is
    ///   `(now - last_entry) - cadence`, clamped at zero, and the budget is
    ///   the timeout.
    ///
    /// A zero timeout claims no cadence and is skipped entirely, which keeps
    /// `Future::wait`-style busy spins out of the statistic and off the grid.
    fn record_release_jitter(&mut self, timeout: core::time::Duration) -> u64 {
        let timeout_us = timeout.as_micros().min(u64::MAX as u128) as u64;
        if !self.spin_nominal_self_paced() {
            if timeout_us == 0 {
                return 0;
            }
            let Some(now) = self.now_us() else {
                return timeout_us;
            };
            // phase-436 A2b -- a wait-paced declaration supplies the grid's
            // period; otherwise the timeout stands in for it.
            let period_us = if self.spin_nominal_declared_us != 0 {
                self.spin_nominal_declared_us
            } else {
                timeout_us
            };
            self.spin_nominal_us = period_us;
            if self.grid.period_us != period_us {
                // First periodic spin, or a new period: anchor here, so the
                // first park is a whole period exactly as before.
                self.grid.period_us = period_us;
                self.grid.next_us = now.saturating_add(period_us);
            } else if now >= self.grid.next_us.saturating_add(period_us) {
                // The loop came back a whole period or more after its next
                // release was due: serve the latest due point once and drop
                // the ones before it. The first dropped point is a release
                // that never happened, so its lateness at this moment (a
                // period or more) is what the jitter rule judges.
                let missed = (now - self.grid.next_us) / period_us;
                self.note_dropped_release(now - self.grid.next_us);
                self.grid.skipped = self
                    .grid
                    .skipped
                    .saturating_add(missed.min(u32::MAX as u64) as u32);
                self.grid.next_us = self
                    .grid
                    .next_us
                    .saturating_add(missed.saturating_mul(period_us));
            }
            // The timeout still bounds the wait. With a declared period it
            // may be shorter than the period (a caller that passes whole
            // milliseconds for a 1.5 ms cadence); a wake before the grid
            // point is then not a release, and the next spin parks again.
            return self.grid.next_us.saturating_sub(now).min(timeout_us);
        }
        // phase-474 I7 -- the violation reporter's own time since the last
        // sample is not a late release (see `flush_violation_reports`). Taken
        // first, so a spin that judges nothing does not carry it forward.
        let report_us = core::mem::take(&mut self.violations.reports.debt_us);
        let nominal_us = self.spin_nominal_declared_us;
        let Some(now) = self.now_us() else {
            return timeout_us;
        };
        self.spin_nominal_us = nominal_us;
        if let Some(last) = self.last_spin_entry_us {
            let interval = now.saturating_sub(last).saturating_sub(report_us);
            self.total_wakes = self.total_wakes.saturating_add(1);
            if let Some(late) = interval.checked_sub(nominal_us)
                && late > 0
            {
                self.count_late_wake(late);
            }
        }
        self.last_spin_entry_us = Some(now);
        timeout_us
    }

    /// phase-474 I11 -- judge a grid release, at the clock read after the
    /// park. A spin that wakes before its grid point (data arrived, a timer
    /// or another source was due first) is not a release: it dispatches and
    /// leaves the grid where it was. One that wakes at or after it is THE
    /// release of that point, late by `now - grid.next_us` (less the
    /// violation reporter's own time, phase-474 I7), and the grid advances by
    /// one period. Points the park itself overslept by a whole period are
    /// skipped at the next entry, not served in a burst.
    fn record_grid_release(&mut self, now: u64) {
        if self.spin_nominal_self_paced() || self.grid.period_us == 0 {
            return;
        }
        if now < self.grid.next_us {
            return;
        }
        let report_us = core::mem::take(&mut self.violations.reports.debt_us);
        let late = now
            .saturating_sub(self.grid.next_us)
            .saturating_sub(report_us);
        self.total_wakes = self.total_wakes.saturating_add(1);
        if late > 0 {
            self.count_late_wake(late);
        }
        self.grid.next_us = self.grid.next_us.saturating_add(self.grid.period_us);
        if now >= self.grid.next_us {
            // The park overslept the following point(s) too. This wake serves
            // one release; the points it ran past are skipped, not released
            // back to back on the next spins.
            let missed = (now - self.grid.next_us) / self.grid.period_us + 1;
            self.grid.skipped = self
                .grid
                .skipped
                .saturating_add(missed.min(u32::MAX as u64) as u32);
            self.grid.next_us = self
                .grid
                .next_us
                .saturating_add(missed.saturating_mul(self.grid.period_us));
        }
    }

    /// One wake that came back `late_us` (> 0) after its release was due.
    fn count_late_wake(&mut self, late_us: u64) {
        self.late_wakes = self.late_wakes.saturating_add(1);
        if late_us > self.release_jitter_granularity_us() {
            self.late_wakes_beyond_granule = self.late_wakes_beyond_granule.saturating_add(1);
        }
        if late_us > self.max_release_jitter_us {
            self.max_release_jitter_us = late_us;
        }
    }

    /// A cadence the caller meets with its own sleep between spins.
    fn spin_nominal_self_paced(&self) -> bool {
        self.spin_nominal_declared_us != 0 && !self.spin_nominal_wait_paced
    }

    /// The lateness of a grid release that was dropped rather than served,
    /// into the high-water the jitter rule reads (not into the wake counts:
    /// no wake happened).
    fn note_dropped_release(&mut self, late_us: u64) {
        let late = late_us.saturating_sub(core::mem::take(&mut self.violations.reports.debt_us));
        if late > self.max_release_jitter_us {
            self.max_release_jitter_us = late;
        }
    }

    /// Grid releases skipped since the last
    /// `clear_release_jitter_stats`, because the loop came back after they
    /// were due. Zero for a declared-cadence or zero-timeout caller.
    pub fn skipped_releases(&self) -> u32 {
        self.grid.skipped
    }

    /// Release-jitter statistics from the spin loop: worst lateness in
    /// microseconds, the number of wakes that were already late, and the
    /// number of wakes total.
    ///
    /// The maximum is the figure of merit, and the ratio is what tells the
    /// two failures apart: one late wake in ten thousand is a glitch, ten
    /// thousand in ten thousand means the period cannot be met at all.
    ///
    /// Zero on a build with no clock -- `spin_period` refuses to run at all
    /// there, so there is nothing to have measured.
    pub fn release_jitter(&self) -> (u64, u32, u32) {
        (
            self.max_release_jitter_us,
            self.late_wakes,
            self.total_wakes,
        )
    }

    /// Of the `late` wakes `release_jitter` counts, those
    /// late by more than [`Self::release_jitter_granularity_us`].
    ///
    /// A wake is late at one microsecond past its release. A loop paced by a
    /// tick-granular park comes back up to a tick past it on every wake, by
    /// design, so `late` approaches `total` on a loop that is keeping its
    /// period perfectly well. This count leaves that rounding out: it is the
    /// lateness the measurement can actually resolve. Cleared with the rest.
    pub fn late_wakes_beyond_granularity(&self) -> u32 {
        self.late_wakes_beyond_granule
    }

    /// Reset the release-jitter statistics. For monitoring code that logs
    /// and clears per window, so a single early outlier does not pin the
    /// maximum for the life of the process.
    pub fn clear_release_jitter_stats(&mut self) {
        self.max_release_jitter_us = 0;
        self.late_wakes = 0;
        self.late_wakes_beyond_granule = 0;
        self.total_wakes = 0;
        self.last_spin_entry_us = None;
        self.jitter_reported_us = 0;
        self.grid.skipped = 0;
    }

    pub fn set_fault_handler(&mut self, f: fn(&super::monitor::Violation)) {
        self.fault_fn = Some(f);
    }

    /// Install the REACTION hook: `f(event, ctx)` is called on the
    /// spin thread when a supervised route passes its deadline
    /// (`route-deadline-runtime`), with the row's reaction id, row index and
    /// mechanism. It also stands in for [`Self::set_fault_handler`] on a
    /// `DeadlineAction::Fault` when no fault handler is set (reaction id 0,
    /// the sched-context slot as the row), so a C or C++ image has a fault
    /// path that does not panic. Replaces any earlier hook; `None` removes it.
    ///
    /// The hook must not block and must not re-enter this executor: it starts
    /// the fallback, or hands it to another thread, and returns.
    pub fn set_reaction_hook(
        &mut self,
        hook: Option<(super::monitor::ReactionHookFn, *mut core::ffi::c_void)>,
    ) {
        self.reaction_hook = hook;
    }

    /// Install the lock every
    /// FFI entry and every worker pass takes on this executor (`None` removes
    /// it). Call it while no second thread can reach the executor: a runner
    /// installs it before it spawns a level.
    pub fn set_exec_lock(&mut self, lock: Option<super::exec_lock::ExecLock>) {
        self.exec_lock = lock;
    }

    /// phase-509 P9b -- the installed lock, if any.
    pub(crate) fn exec_lock(&self) -> Option<super::exec_lock::ExecLock> {
        self.exec_lock
    }

    /// phase-509 P9b item 2 -- whether the callback of `slot` runs in a window
    /// on a thread other than the calling one. An operation on such an entry
    /// would race the callback, so the entry accessors answer as for a stale
    /// handle and cancel / reset are deferred to the end of the dispatch.
    /// `false` with no window open, which is every one-level image.
    pub(crate) fn running_elsewhere(&self, slot: usize) -> bool {
        if self.running.is_null() {
            return false;
        }
        let Some(me) = self.exec_lock.and_then(|l| l.current_thread()) else {
            return false;
        };
        let mut r = self.running;
        while !r.is_null() {
            // SAFETY: a record is linked only for its window and unlinked
            // under the lock before its frame ends (`pass`), and the caller
            // holds the lock.
            let rec = unsafe { &*r };
            if rec.slot == slot {
                return rec.thread != me;
            }
            r = rec.next;
        }
        false
    }

    // #5771 -- RFC-0108 D9's in-callback refusal, asked per thread.
    /// Whether the calling thread is inside user code
    /// this executor runs: a callback in an open window, or a parameter,
    /// lifecycle or component-tick callback a pass runs holding the lock
    /// ([`Self::mark_user_code`]). Per thread, so a thread in no callback is
    /// never told it is in one, which the executor-wide `in_dispatch` flag of a
    /// C or C++ header cannot say. `false` with no thread identity, where no
    /// record is ever linked; a caller then falls back to that flag, which is
    /// what an owned pass (one that opens no window) sets.
    ///
    /// Read through raw places, creating no reference to the executor: a pass
    /// up the calling thread's stack may hold one.
    ///
    /// # Safety
    /// `exec` points at a live executor and the caller holds its lock
    /// ([`super::exec_lock::ExecGuard::acquire`]).
    #[doc(hidden)]
    pub unsafe fn calling_thread_in_user_code(exec: *const Self) -> bool {
        // SAFETY: the caller's contract; both fields are read raw.
        let lock = unsafe { core::ptr::read(core::ptr::addr_of!((*exec).exec_lock)) };
        let Some(me) = lock.and_then(|l| l.current_thread()) else {
            return false;
        };
        // SAFETY: as above.
        let mut r = unsafe { core::ptr::read(core::ptr::addr_of!((*exec).running)) };
        while !r.is_null() {
            // SAFETY: a record is linked only while its frame lives and is
            // unlinked under the lock, which the caller holds.
            let rec = unsafe { &*r };
            if rec.thread == me {
                return true;
            }
            r = rec.next;
        }
        false
    }

    /// #5771 -- mark the calling thread as running user code the pass calls
    /// while HOLDING the lock (no window): parameter on-set callbacks,
    /// lifecycle transitions, component ticks. `rec` names no slot
    /// ([`super::exec_lock::NOT_A_SLOT`]), so [`Self::running_elsewhere`]
    /// never matches it; only [`Self::calling_thread_in_user_code`] reads it.
    /// Links nothing without thread identity.
    ///
    /// #6379 -- the mark is a [`RunningLink`], so it is unlinked however the
    /// region ends: an early return, or a panic unwinding out of the user
    /// code, never leaves the list pointing into a dead frame.
    ///
    /// # Safety
    /// `this` is the live executor, its lock held by the calling thread for
    /// the guard's whole life (it unlinks under that lock when it drops).
    pub(super) unsafe fn mark_user_code<'r>(
        this: *mut Self,
        rec: &'r mut super::exec_lock::Running,
    ) -> Option<RunningLink<'r, 's>> {
        // SAFETY: the caller's contract; read raw.
        let lock = unsafe { core::ptr::read(core::ptr::addr_of!((*this).exec_lock)) };
        let me = lock.and_then(|l| l.current_thread())?;
        rec.slot = super::exec_lock::NOT_A_SLOT;
        rec.thread = me;
        // SAFETY: the caller's contract.
        Some(unsafe { RunningLink::link(this, rec) })
    }

    /// phase-509 P9b item 2 -- link `rec` into the open windows, as the
    /// record of the callback this thread is about to run in one.
    ///
    /// #6379 -- returned as a [`RunningLink`], declared BEFORE the window it
    /// marks: locals drop in reverse order, so on any exit the window drops
    /// first, taking the lock back, and the record is unlinked under it.
    ///
    /// # Safety
    /// As [`Self::mark_user_code`]; and the guard is dropped only while the
    /// lock is held (after the window it marks has closed).
    pub(super) unsafe fn link_window<'r>(
        this: *mut Self,
        rec: &'r mut super::exec_lock::Running,
    ) -> RunningLink<'r, 's> {
        // SAFETY: the caller's contract.
        unsafe { RunningLink::link(this, rec) }
    }

    /// phase-509 P9b item 2 -- the dispatch level of `slot`'s occupant: its
    /// sched context's bucket, and inside `Normal` its rank.
    pub(super) fn slot_level(&self, slot: usize) -> u8 {
        let rank = self.slot_tags.get(slot).map_or(0, |t| t.rank);
        self.level_of(self.sched_context_bindings[slot], rank)
    }

    /// The dispatch level a callback bound to `sc` at `rank` runs at: `sc`'s
    /// bucket, and inside `Normal` the rank. A context that does not exist
    /// counts as the default (`Normal`).
    fn level_of(&self, sc: super::sched_context::SchedContextId, rank: u8) -> u8 {
        let priority = self
            .sched_contexts
            .get(sc.0 as usize)
            .and_then(|s| s.as_ref())
            .map_or(super::sched_context::Priority::Normal, |sc| sc.priority);
        priority.dispatch_level(rank)
    }

    /// phase-509 P9b item 2 -- the slots whose dispatch level is in `band`.
    /// Every slot for [`super::scheduler::Band::ALL`], the one-level worker's
    /// band, without looking at one.
    fn band_slots(&self, level: u8, band: super::scheduler::Band) -> super::slot_mask::SlotMask {
        // Issue 2541 -- every slot of the table: the carve caps it at the
        // mask's capacity, so the old `.min(64)` dropped nothing here any more.
        let slots = self.entries.len().min(MAX_CALLBACK_SLOTS);
        // phase-509 P9b item 4 -- levels that own their slots by
        // registration (a level runner): the worker of `level` runs exactly
        // what its level's setup registered, whatever the ranks say.
        if self.worker.registering_level != super::scheduler::NO_OWNING_LEVEL {
            let mut mask = super::slot_mask::SlotMask::EMPTY;
            for i in 0..slots {
                if self.entries[i].is_some()
                    && self.slot_tags.get(i).is_some_and(|t| t.level == level)
                {
                    mask.set(i);
                }
            }
            return mask;
        }
        if band == super::scheduler::Band::ALL {
            return super::slot_mask::SlotMask::ALL;
        }
        let mut mask = super::slot_mask::SlotMask::EMPTY;
        for i in 0..slots {
            if self.entries[i].is_some() && band.contains(self.slot_level(i)) {
                mask.set(i);
            }
        }
        mask
    }

    /// The callbacks registered from now on belong
    /// to level `level`: its worker runs them, and no other does. The first
    /// call switches the executor to levels that own their slots by
    /// registration (a level runner sets each level up in turn); until then,
    /// and on every image that never calls it, a worker's band of dispatch
    /// levels decides.
    // #6466.
    /// Seat a worker on `level` for a level runner: `false`, and
    /// nothing changes, when the level already has one (or is past the
    /// level count). One worker per level is what keeps a mutually exclusive
    /// group's members from running at once, so a second is refused, as the
    /// C++ level open refuses a seated level.
    pub fn seat_level_worker(&mut self, level: u8) -> bool {
        if usize::from(level) >= super::level_liveness::MAX_LEVELS {
            return false;
        }
        let bit = 1u32 << level;
        if self.level_workers_seated & bit != 0 {
            return false;
        }
        self.level_workers_seated |= bit;
        true
    }

    pub fn set_registering_level(&mut self, level: u8) {
        self.worker.registering_level = level.min(super::scheduler::NO_OWNING_LEVEL - 1);
        // Issue 2018 -- a level's own scheduling context is set after it
        // becomes the registering level, never inherited from the last one.
        self.worker.registering_sched = 0;
    }

    /// Give the registering level its own
    /// scheduling context: the one its sched task's policy lowers to
    /// ([`SchedContext::from_sched_task_policy`](super::sched_context::SchedContext::from_sched_task_policy)).
    /// Callbacks registered from now on, until the registering level
    /// changes, bind to it unless a node or callback-group binding names
    /// another. A level's budget is then charged to that level alone, never
    /// to the executor's default context, which every level shares.
    ///
    /// A `Sporadic` context is created with the executor's cooperative
    /// budget (it skips the level's callbacks once the budget is spent, until
    /// the period refills it). A runner whose kernel enforces the same
    /// budget on the level's thread hands it to the kernel with
    /// [`Self::defer_budget_to_kernel`], so the budget is enforced exactly
    /// once.
    pub fn set_level_sched_context(
        &mut self,
        sc: super::sched_context::SchedContext,
    ) -> Result<super::sched_context::SchedContextId, NodeError> {
        let id = self.create_sched_context(sc)?;
        self.worker.registering_sched = id.0;
        Ok(id)
    }

    /// The kernel enforces `sc`'s budget on the level's thread
    /// (NuttX `SCHED_SPORADIC`, Linux `SCHED_DEADLINE`), so the executor
    /// stops enforcing it: the context keeps its class, budget, period and
    /// deadline, and its callbacks are no longer skipped for want of budget.
    /// One enforcer per level, with one set of numbers. `false` when `sc`
    /// carries no cooperative budget (nothing to hand over).
    pub fn defer_budget_to_kernel(&mut self, sc: super::sched_context::SchedContextId) -> bool {
        match self.sporadic_states.get_mut(sc.0 as usize) {
            Some(st @ Some(_)) => {
                *st = None;
                true
            }
            _ => false,
        }
    }

    /// Whether `sc`'s budget is enforced by this executor
    /// (a cooperative `Sporadic` context the kernel was not handed).
    pub fn enforces_budget(&self, sc: super::sched_context::SchedContextId) -> bool {
        self.sporadic_states
            .get(sc.0 as usize)
            .is_some_and(|s| s.is_some())
    }

    /// The level that owns what is registered now, `None` until
    /// a level runner first calls [`Self::set_registering_level`].
    pub fn registering_level(&self) -> Option<u8> {
        (self.worker.registering_level != super::scheduler::NO_OWNING_LEVEL)
            .then_some(self.worker.registering_level)
    }

    /// Whether a pass ticks a component (or anything else
    /// registered) owned by `owner`, the level recorded at registration
    /// (`None`: no level owned it).
    ///
    /// `band_level` is the level of a band pass ([`Self::spin_band_once`]),
    /// `None` for a pass of the executor's own worker. When the levels own
    /// their slots by registration, a band pass ticks only its level's, and
    /// the executor's own worker (the boot level) ticks its own level's and
    /// any registered before a level was set. Otherwise the executor's own
    /// worker ticks everything and a band pass nothing, as before levels.
    pub fn pass_ticks_owner(&self, band_level: Option<u8>, owner: Option<u8>) -> bool {
        let owning = self.worker.registering_level != super::scheduler::NO_OWNING_LEVEL;
        match band_level {
            Some(l) => owning && owner == Some(l),
            None => !owning || owner.is_none() || owner == Some(self.worker.level),
        }
    }

    /// The band the executor's own worker runs:
    /// every level by default. With band workers over the same executor
    /// ([`Self::spin_band_once`]), the bands must partition the levels, so
    /// each callback has one worker.
    pub fn set_worker_band(&mut self, band: super::scheduler::Band) {
        self.worker.band = band;
    }

    /// One pass of the executor's own worker, through
    /// a raw pointer: `spin_once`, except that with a lock that has a thread
    /// identity installed ([`super::exec_lock::ExecLock::with_thread_id`]) the
    /// lock is released around each user callback, so other threads (band
    /// workers, FFI callers) reach the executor while it runs.
    ///
    /// # Safety
    /// `this` points at a live executor. If any other thread can reach it, a
    /// lock is installed and the calling thread holds it exactly once, and
    /// every other thread takes it before touching the executor. No reference
    /// to the executor is live in the caller across this call.
    pub unsafe fn spin_once_shared(
        this: *mut Self,
        timeout: core::time::Duration,
    ) -> SpinOnceResult {
        let mut discarded = None;
        // SAFETY: the caller's contract is `pass`'s.
        unsafe { Self::pass(this, PassMode::Shared, timeout, &mut discarded) }
    }

    /// One pass of a band worker over an executor it
    /// shares: the readiness of `worker`'s band, then its callbacks, most
    /// urgent level first, the lock released around each one as in
    /// [`Self::spin_once_shared`]. A band pass does not park, drive the
    /// transport or run the executor-wide chores (parameter and lifecycle
    /// services, the monitors' rules): the executor's own worker does.
    /// It does tick the components its level registered
    /// ([`Self::pass_ticks_owner`]), and the executor's own worker then does
    /// not.
    ///
    /// A worker with a waiter
    /// ([`super::scheduler::BandWorker::with_waiter`]) first parks, the lock
    /// released, for at most `timeout`: until its band's next timer is due or
    /// an arrival in its band signals it. Without one, `timeout` is unused
    /// and the pass polls.
    ///
    /// # Safety
    /// As [`Self::spin_once_shared`].
    pub unsafe fn spin_band_once(
        this: *mut Self,
        worker: &mut super::scheduler::BandWorker,
        timeout: core::time::Duration,
    ) -> SpinOnceResult {
        let mut discarded = None;
        // SAFETY: the caller's contract is `pass`'s.
        unsafe { Self::pass(this, PassMode::Band(worker), timeout, &mut discarded) }
    }

    /// Link `worker`'s waiter into this executor's
    /// arrival routing: an arrival attributed to a slot of its
    /// band then wakes it alone, an unattributed one wakes it with the rest.
    /// A worker with no waiter polls; this is then a no-op, as on a build
    /// with no arrival path. Attach each waiter to one executor, once.
    pub fn attach_band_worker(&mut self, worker: &super::scheduler::BandWorker) {
        let Some(waiter) = worker.waiter else {
            return;
        };
        waiter
            .slots
            .store(self.band_slots(worker.level, worker.band));
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(ctx) = self.wake_ctx.as_ref() {
            let w = waiter as *const super::scheduler::BandWaiter as *mut _;
            let head = &ctx.band_waiters;
            let mut cur = head.load(portable_atomic::Ordering::Acquire);
            loop {
                waiter.next.store(cur, portable_atomic::Ordering::Release);
                match head.compare_exchange(
                    cur,
                    w,
                    portable_atomic::Ordering::AcqRel,
                    portable_atomic::Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(now) => cur = now,
                }
            }
        }
    }

    /// phase-509 P9b item 2 -- a band pass's prelude: check in as its level,
    /// read the clock, and credit its timers with the time since ITS previous
    /// pass. Item 3: with a waiter and a positive `timeout`, park first, with
    /// the lock released, until the band's next timer is due, an arrival in
    /// the band signals the waiter, or `timeout` passes.
    ///
    /// # Safety
    /// As [`Self::owned_prelude`].
    unsafe fn band_prelude(
        this: *mut Self,
        window_lock: Option<super::exec_lock::ExecLock>,
        w: &mut super::scheduler::BandWorker,
        timeout: core::time::Duration,
    ) -> (Option<u64>, u64) {
        // SAFETY: the caller's contract; derived again after the park.
        let mut s: &mut Self = unsafe { &mut *this };
        if let Some(waiter) = w.waiter {
            let mask = s.band_slots(w.level, w.band);
            waiter.slots.store(mask);
            let budget_us = timeout.as_micros().min(u64::MAX as u128) as u64;
            // A band timer's remainder is as of the worker's last pass; the
            // time since is already spent.
            let since_us = match (s.now_us(), w.last_spin_end_us) {
                (Some(now), Some(prev)) => now.saturating_sub(prev),
                _ => 0,
            };
            let bound_us = s
                .next_timer_deadline_in_us(mask)
                .map_or(budget_us, |t| t.saturating_sub(since_us).min(budget_us));
            if bound_us > 0 && !s.band_has_arrivals(mask) {
                let window = window_lock.map(super::exec_lock::Window::open);
                waiter.wait_us(bound_us);
                drop(window);
                // SAFETY: the lock is held again.
                s = unsafe { &mut *this };
            }
        }
        let now = s.now_us();
        super::level_liveness::LEVELS.check_in(w.level, now);
        match now {
            Some(now) => {
                let prev = w.last_spin_end_us.unwrap_or(now);
                w.last_spin_end_us = Some(now);
                (Some(now), now.saturating_sub(prev))
            }
            None => (None, 0),
        }
    }

    /// phase-509 P9b item 3 -- whether an arrival for one of `mask`'s slots
    /// is already in the ready word (it then does not park).
    fn band_has_arrivals(&self, mask: super::slot_mask::SlotMask) -> bool {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(ctx) = self.wake_ctx.as_ref() {
            return ctx.ready.intersects(mask);
        }
        let _ = mask;
        false
    }

    /// End-of-pass credit of silence evidence (#6586): see
    /// [`super::monitor::credit_silence_evidence`].
    fn credit_silence_evidence(&mut self) {
        if self.age_table.is_empty() {
            return;
        }
        let Some(now_us) = self.now_us() else {
            return;
        };
        super::monitor::credit_silence_evidence(self.age_table, &mut self.age_states, now_us);
    }

    /// Time from now to the earliest close of an open contract-monitor
    /// window (silence or rate), µs, or `None` when none is waiting: the
    /// park's deadline source for the rules judged by the clock (#6586), as
    /// [`Self::route_next_due_us`] is for routes.
    pub(crate) fn monitor_window_next_due_us(&self) -> Option<u64> {
        // No table, no clock read: this runs on every park.
        if self.age_table.is_empty() && self.monitor_table.is_empty() {
            return None;
        }
        let now_us = (self.clock_us_fn?)();
        let silence = super::monitor::silence_next_due_us(self.age_table, &self.age_states, now_us);
        let rate =
            super::monitor::rate_next_due_us(self.monitor_table, &self.monitor_states, now_us);
        match (silence, rate) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Microseconds from now to the earliest deadline of a pending
    /// supervised route (0 when one is due), or `None` when none is waiting or
    /// the executor has no clock. A port that supervises with its own timer
    /// (`MECHANISM_TIMER`) re-arms it from this after each spin.
    pub fn route_next_due_us(&self) -> Option<u64> {
        // No table, no clock read: this runs on every park.
        if self.monitor_table.is_empty() {
            return None;
        }
        let clock = self.clock_us_fn?;
        super::monitor::route_next_due_us(self.monitor_table, clock())
    }

    /// Wall microseconds since the last spin ended, the origin every timer's
    /// `elapsed_us` is credited from; 0 without a clock.
    fn since_last_spin_end_us(&self) -> u64 {
        match (self.clock_us_fn, self.last_spin_end_us) {
            (Some(clock), Some(prev)) => clock().saturating_sub(prev),
            _ => 0,
        }
    }

    /// A [`RouteWatch`](super::monitor::RouteWatch) over this
    /// executor's supervised routes, which a port's timer or reaction thread
    /// reads from outside the spin thread: at its expiry it sees a route the
    /// running spin has already answered, without waiting for the spin to
    /// return. `None` without a monitor table or a clock. Take it after
    /// `set_monitor_table` and any clock change.
    pub fn route_watch(&self) -> Option<super::monitor::RouteWatch> {
        if self.monitor_table.is_empty() {
            return None;
        }
        let clock = self.clock_us_fn?;
        Some(super::monitor::RouteWatch::new(self.monitor_table, clock))
    }

    /// Issue 0515 — warn about periods the spin cadence cannot express.
    ///
    /// A timer fires on the first spin at or after its period elapses, so
    /// a period that is not an integer multiple of the executor's spin
    /// period lands on the spin grid instead of the declared cadence: a
    /// 33 ms timer on a 5 ms spin alternates 35 ms / 30 ms, mean 33.0.
    /// The rate is preserved and no activation is dropped, so every
    /// runtime rule is (correctly) silent — the jitter stays invisible
    /// until someone measures cadence on target.
    ///
    /// Runs ONCE, on the first spin carrying a non-zero timeout, because
    /// that timeout is where the sched task's declared spin period becomes
    /// visible down here. A resolve-time diagnostic would be better
    /// still — the toolchain holds both numbers before the image is
    /// built — but this backstop needs no board or codegen change and
    /// catches hand-written spin loops too.
    /// phase-436 W1 (issue 1192) — how long the executor may park, in
    /// microseconds, given the caller's budget.
    ///
    /// The park used to be bounded by the caller's timeout narrowed by exactly
    /// one input, the BACKEND's `next_deadline_ms`. A registered timer is a
    /// deadline the EXECUTOR owns, and nothing let it shorten the sleep — so
    /// ~~`spin_default`~~'s 50 ms slept straight past a 10 ms timer, and the
    /// activations then arrived in the burst issue 0505 describes.
    ///
    /// This is the `min` over the deadline sources phase-436 names. The
    /// caller's budget is always a member, so the result is never unbounded
    /// and never zero-by-omission: with no timers registered the budget
    /// stands, which keeps a long idle wait a wait rather than a poll.
    ///
    /// Distinct from issue 0515's audit, which warns that a period does not
    /// divide the spin grid. That takes the grid as given; this moves it.
    ///
    /// `#[cfg(test)]`-gated (matching `mod tests`'s own gate in `mod.rs`):
    /// production code calls `next_wake_bound_attributed_us` directly to get
    /// the source alongside the bound, so this `.0`-only convenience has no
    /// caller outside the test module and is dead code in any build that
    /// does not compile it (every `cargo check`/`cargo doc`, and `cargo test
    /// --features rmw-cffi`, which excludes `mod tests` too).
    #[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
    pub(crate) fn next_wake_bound_us(&self, budget_us: u64) -> u64 {
        self.next_wake_bound_attributed_us(budget_us, None).0
    }

    /// Contribute a deadline source.
    ///
    /// The core never names an RTOS: a port registers `k_poll`, `epoll`, a
    /// queue set or a device ISR here, and the executor only ever asks "when
    /// will you next need me?".
    ///
    /// Refuses past capacity rather than dropping silently. A source that was
    /// quietly discarded would leave the executor sleeping past a deadline it
    /// had been told about, which is the failure this whole phase exists to
    /// remove.
    pub fn register_wake_source(
        &mut self,
        next: NextDeadlineFn,
        ctx: *mut core::ffi::c_void,
    ) -> Result<WakeSourceId, NodeError> {
        if self.worker.wake_source_count as usize >= MAX_WAKE_SOURCES {
            return Err(NodeError::ExecutorFull);
        }
        let idx = self.worker.wake_source_count as usize;
        self.worker.wake_sources[idx] = Some(WakeSourceSlot { next, ctx });
        self.worker.wake_source_count += 1;
        Ok(WakeSourceId::Platform(idx as u8))
    }

    /// Install THE thing that blocks. Singular by nature — only one primitive
    /// can actually wait — so this replaces whatever was there.
    /// `granularity_us` is the finest park this primitive can actually
    /// express. The port states it because only the port knows: the ABI
    /// signature is not the limit — an RTOS tick is a second, coarser one, and
    /// a timespec primitive is a finer one.
    pub(crate) fn set_park_primitive(
        &mut self,
        park: ParkUntilFn,
        ctx: *mut core::ffi::c_void,
        granularity_us: u64,
    ) {
        self.worker.park_primitive = Some((park, ctx));
        self.worker.park_granularity_declared_us = granularity_us;
    }

    /// Issue 2225 (RFC-0113 D9) -- install (`Some`) or clear (`None`) the hook
    /// the executor's wake object calls after every signal: a backend's
    /// arrival callback, an attributed entity wake, the signal-fd worker. The
    /// wake half of a yielding park slot, for a sched task that never waits on the
    /// object itself. Returns `false` when this build has no wake object.
    ///
    /// `ctx` must outlive the hook: clear it before `ctx` goes away.
    pub(crate) fn set_wake_hook(
        &mut self,
        hook: Option<WakeHookFn>,
        ctx: *mut core::ffi::c_void,
    ) -> bool {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(w) = self.node_wake.as_ref() {
            w.set_hook(hook, ctx);
            return true;
        }
        let _ = (hook, ctx);
        false
    }

    /// The wake primitive a port must hand its `ParkUntilFn` as `ctx`, or NULL
    /// when this build has none.
    ///
    /// phase-436 W7 — a park that waits on its own fresh object is NOT
    /// breakable by the backend's listener, and installing one makes latency
    /// worse: once a port has parked, the transport drain drops to
    /// non-blocking, so an unbreakable park sleeps out its full deadline with
    /// data already waiting. Waiting on THIS object keeps the async break.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn wake_raw_ptr(&self) -> *mut core::ffi::c_void {
        match self.node_wake.as_ref() {
            Some(w) => w.raw_ptr(),
            None => core::ptr::null_mut(),
        }
    }

    /// The level this executor runs, 0 the
    /// most urgent. An executor's runner sets it ([`Self::set_level`]); one it
    /// never set is level 0, which is every executor of a one-level image.
    /// It matches the generated `NROS_ENTRY_LEVEL_OF_<node>` of the nodes the
    /// executor hosts.
    pub fn level(&self) -> u8 {
        self.worker.level
    }

    /// Set the level this executor runs; its spins check in
    /// as that level. `false`, and nothing changed, at or past
    /// [`MAX_LEVELS`](super::MAX_LEVELS).
    pub fn set_level(&mut self, level: u8) -> bool {
        if level as usize >= super::level_liveness::MAX_LEVELS {
            return false;
        }
        self.worker.level = level;
        true
    }

    /// Whether a platform park primitive is installed.
    pub fn has_park_primitive(&self) -> bool {
        self.worker.park_primitive.is_some()
    }

    /// The bound and the source that produced it: the `min` over every
    /// deadline source, with the caller's budget as an ordinary member.
    ///
    /// The budget being a member is what makes the result never unbounded and
    /// never zero-by-omission, and it is why "no sources registered" needs no
    /// special case.
    pub(crate) fn next_wake_bound_attributed_us(
        &self,
        budget_us: u64,
        session_us: Option<u64>,
    ) -> (u64, WakeSourceId) {
        let mut best = (budget_us, WakeSourceId::CallerBudget);

        // The backend's next internal event is a MEMBER, not a pre-cap. It was
        // folded into the budget upstream, which meant a park the session
        // actually won reported `CallerBudget` — the attribution named the
        // wrong source, and "why did we wake" is the question attribution
        // exists to answer.
        if let Some(s) = session_us
            && s < best.0
        {
            best = (s, WakeSourceId::Session);
        }

        // Issue 2143 -- a timer's remainder is as of the last spin's END, the
        // point its `elapsed_us` was last credited; the time the host spent
        // since (a sleep between spins, the work of its own loop) is already
        // spent. Without this the bound was measured from a stale origin and
        // overslept the timer by exactly that gap -- the band prelude makes the
        // same correction for its own worker.
        if let Some(timer_us) = self
            .next_timer_deadline_us()
            .map(|t| t.saturating_sub(self.since_last_spin_end_us()))
            && timer_us < best.0
        {
            best = (timer_us, WakeSourceId::Timer);
        }

        // phase-503 — a supervised route's deadline is the executor's own, like
        // a timer's: the park must end there, or a route whose output never
        // comes is judged only when something else wakes the loop.
        if let Some(due_us) = self.route_next_due_us()
            && due_us < best.0
        {
            best = (due_us, WakeSourceId::RouteDeadline);
        }

        // #6586 -- a monitor window's close is the executor's own deadline
        // too. With no timer and every session able to end the park, nothing
        // else wakes the loop before the entry's idle budget, so a silent
        // input or a stopped stream was judged up to that budget late.
        if let Some(due_us) = self.monitor_window_next_due_us()
            && due_us < best.0
        {
            best = (due_us, WakeSourceId::MonitorWindow);
        }

        for (i, slot) in self.worker.wake_sources.iter().enumerate() {
            let Some(slot) = slot else { continue };
            // SAFETY: the callback and ctx were supplied together by the port
            // through `register_wake_source` and outlive the executor by its
            // contract; the call takes no ownership.
            let due = unsafe { (slot.next)(slot.ctx) };
            // `u64::MAX` is "nothing pending" — an async source spells itself
            // this way and breaks the park by signalling instead.
            if due != u64::MAX && due < best.0 {
                best = (due, WakeSourceId::Platform(i as u8));
            }
        }

        best
    }

    /// The bound the last park used, and which source won it.
    pub fn last_park(&self) -> (u64, WakeSourceId) {
        (self.worker.last_park_bound_us, self.worker.last_park_source)
    }

    /// The park the platform was actually asked for, after
    /// rounding the request up to an expressible value.
    ///
    /// Differs from `last_park().0` exactly when the request did not land on
    /// the platform's grid. Both are reported because a cadence that cannot be
    /// waited in must not be presented as if it were met.
    pub fn last_park_achieved_us(&self) -> u64 {
        self.worker.last_park_achieved_us
    }

    /// The granularity the release-jitter
    /// measurement was actually made at, in microseconds.
    ///
    /// The jitter statistic is reported in microseconds, but the mechanism
    /// that PACES the loop decides how fine it can honestly be, and there are
    /// two mechanisms:
    ///
    /// * **No declared cadence** — the loop is paced by the blocking wait
    ///   itself, so it cannot come round more precisely than one park granule.
    ///   Reporting µs there is precision the wait cannot deliver.
    /// * **A declared cadence** (`set_spin_nominal_us`) — the caller paces
    ///   itself, as nros-cpp's sched tasks do with `platform_sleep_us` between
    ///   spins. That sleep is finer than the wait, so the measurement really
    ///   is good to a microsecond and coarsening it would understate it.
    ///
    /// Reported rather than applied: this does not change what the monitor
    /// judges, because silently coarsening a bound could mask real lateness.
    /// It says what the number is worth.
    pub fn release_jitter_granularity_us(&self) -> u64 {
        if self.spin_nominal_self_paced() {
            1
        } else {
            self.park_granularity_us()
        }
    }

    /// The finest park this build can actually express, in microseconds.
    ///
    /// Comes from the INSTALLED primitive, because only the port knows. The
    /// exported ABI signature is not the limit in either direction (issue
    /// 1242):
    ///
    /// * an RTOS tick is a COARSER limit — ThreadX pins
    ///   `TX_TIMER_TICKS_PER_SECOND = 100`, a 10 ms tick, so a 1 ms park is not
    ///   achievable there however the ABI is spelled;
    /// * a timespec primitive is a FINER one — POSIX's `sem_timedwait` and
    ///   `pthread_cond_timedwait` are nanosecond-native, and only the
    ///   `uint32_t timeout_ms` signature floors them at a millisecond.
    ///
    /// This was a hardcoded `1_000` justified by "every `nros_platform_wake_*`
    /// port takes `uint32_t timeout_ms`". That was right for FreeRTOS by
    /// coincidence and wrong for the other two, and it made the W3 jitter
    /// report over-claim on ThreadX — the failure W3 exists to prevent,
    /// reproduced one layer below W3 in its own dependency.
    ///
    /// With nothing installed the fallback is 1 ms, which IS the honest floor
    /// of the `wake_wait_ms` ABI every port exports today.
    ///
    /// The declared granularity counts only while the park is USABLE. An
    /// executor whose backend has no live wake (XRCE, or a session whose
    /// callback is gone) never parks: `spin_once` waits in the transport's
    /// own receive instead, whose timeout is whole milliseconds. Claiming a
    /// POSIX park's 1 us there over-claimed the jitter report, and worse,
    /// rounded the bound to microseconds that the millisecond wait then
    /// truncated, so a sub-millisecond deadline became a non-blocking receive
    /// and the loop spun hot until it passed.
    pub fn park_granularity_us(&self) -> u64 {
        if self.worker.park_granularity_declared_us != 0
            && self.worker.park_primitive.is_some()
            && self.park_can_be_woken()
        {
            self.worker.park_granularity_declared_us
        } else {
            1_000
        }
    }

    /// phase-436 — whether a park could be ended early by data arriving.
    ///
    /// A park ends on its bound or on the wake object. With a poll-only
    /// backend (XRCE), or a session whose wake callback is gone, nothing
    /// signals that object, so a park would be a blind sleep and data
    /// arriving mid-park would wait out the whole bound — the Phase 127.C.4
    /// stall (a reliable stream whose ACK lands in a session nobody drives).
    /// Builds without `alloc` + `rmw-cffi` have no wake callback at all and
    /// park as they always did.
    pub(crate) fn park_can_be_woken(&self) -> bool {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        {
            self.async_wake_live()
        }
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        {
            true
        }
    }

    /// The budget an entry's spin loop passes to
    /// [`spin_once`](Self::spin_once).
    ///
    /// An entry loop is `loop { spin_once(budget) }`, and each park already
    /// ends at the next deadline the executor knows (a timer, a backend's next
    /// internal event, a platform source) or on the wake object. So the
    /// budget is not a cadence: it bounds only a park nothing else bounds.
    /// Every entry used to pass 10 ms, which woke an idle tier 100 times a
    /// second whatever its park could do.
    ///
    /// [`ENTRY_IDLE_BUDGET`] when every session can end the wait itself: it
    /// states `Notify` with its wake callback live, or `Waitable` (whose
    /// handle the port multiplexes with the wake object). A cancel and a
    /// hosted termination post the same wake object. Otherwise
    /// [`ENTRY_POLL_BUDGET`]: what is left can wait on the wake object without
    /// its data posting it (a wake fan-out with no free member, more waitable
    /// sessions than one park multiplexes, a port with no wake object), so the
    /// short budget bounds how long its data waits. A session with no
    /// readiness form never gets here: it is refused at open.
    /// An enrolled component whose `tick` does work (it polls a service reply
    /// or completes action goals once per spin) also keeps the slice, so its
    /// tick rate does not change under it.
    pub fn entry_spin_budget(&self) -> core::time::Duration {
        if self.every_session_ends_the_wait() && !self.has_ticking_component() {
            ENTRY_IDLE_BUDGET
        } else {
            ENTRY_POLL_BUDGET
        }
    }

    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    fn every_session_ends_the_wait(&self) -> bool {
        use nros_rmw::{ReadinessSource, Session as _};
        if self.node_wake.is_none() {
            return false;
        }
        let notify_live = self.async_wake_live();
        let primary = core::iter::once(self.session.readiness_source());
        let extra = self.extra_sessions.iter().map(|e| e.readiness_source());
        let mut waitable = 0usize;
        for source in primary.chain(extra) {
            match source {
                ReadinessSource::Waitable(_) => waitable += 1,
                ReadinessSource::Notify if notify_live => {}
                _ => return false,
            }
        }
        // More waitable sessions than one park multiplexes cannot be parked
        // on at all (`waitable_handles`).
        waitable <= MAX_WAITABLE_HANDLES
    }

    #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
    fn every_session_ends_the_wait(&self) -> bool {
        false
    }

    /// phase-521 W3 (RFC-0113 D3) -- write the `ReadinessSource::Waitable`
    /// handles of this executor's sessions (primary first, then the extra
    /// ones) into `out`, and return how many. Asked every spin: a session's
    /// handle exists only once its transport is connected.
    ///
    /// More waitable sessions than `out` holds is answered with ZERO, not a
    /// truncated set: parking on some handles but not others would be a missed
    /// wake. Zero leaves the executor on the short entry budget, whose drain
    /// sees all of them.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn waitable_handles(&self, out: &mut [i32; MAX_WAITABLE_HANDLES]) -> usize {
        use nros_rmw::{ReadinessSource, Session as _};
        let mut n = 0;
        let primary = core::iter::once(self.session.readiness_source());
        let extra = self.extra_sessions.iter().map(|e| e.readiness_source());
        for source in primary.chain(extra) {
            if let ReadinessSource::Waitable(fd) = source {
                if n == out.len() {
                    return 0;
                }
                out[n] = fd;
                n += 1;
            }
        }
        n
    }

    /// Drive the primary session for `timeout_ms`, the transport-side half of
    /// the wait.
    ///
    /// phase-521 W6 (RFC-0113 D2) — after a park this is always a zero, so it
    /// drains rather than waits. The guard slices phase-436 cut a poll-only
    /// backend's receive into are gone with that backend: a session that
    /// states no readiness form is refused at open (D5), so nothing waits
    /// inside a transport's `recv` for a trigger that cannot end it.
    fn drive_primary(&mut self, timeout_ms: i32) -> Result<(), TransportError> {
        self.session.drive_io(timeout_ms)
    }

    pub(crate) fn round_park_up_us(&self, requested_us: u64) -> u64 {
        if requested_us == 0 {
            return 0;
        }
        let g = self.park_granularity_us();
        if g <= 1 {
            return requested_us;
        }
        requested_us.div_ceil(g).saturating_mul(g)
    }

    /// Microseconds until the soonest live timer is due, or `None` when no
    /// timer is pending.
    ///
    /// A timer that is cancelled, or a one-shot that already fired, owes
    /// nothing and must not hold the park short — otherwise the executor keeps
    /// waking on a deadline nobody is waiting for.
    ///
    /// So does a timer whose remainder is not WALL microseconds
    /// ([`TimerClockSource::remaining_is_wall_time`], issue 1321): the number
    /// this returns is handed to the port's park primitive, so a ROS-time
    /// timer's simulated remainder would be a units error — and on a paused
    /// `/clock` a frozen one, waking the image once per timer period forever.
    /// Its wake source is a `/clock` message, which reaches `drive_io` like
    /// any sample.
    ///
    /// phase-509 P9b item 3 -- the executor's own worker's timers: those of
    /// its band (every timer for the one-level worker), so it does not wake
    /// for a timer another band's worker runs.
    pub(crate) fn next_timer_deadline_us(&self) -> Option<u64> {
        self.next_timer_deadline_in_us(self.band_slots(self.worker.level, self.worker.band))
    }

    // phase-562 W10.
    /// The earliest timer deadline of `level`'s band, in
    /// microseconds after that level's most recent pass. `None` when the band
    /// arms no timer.
    ///
    /// A band's timers are credited their elapsed time only by that band's own
    /// pass, so the number is exact only when read at the end of the pass:
    /// that is where a level runner reads it, to arm a board timer whose
    /// interrupt wakes the level. An RTIC level cannot park on a timed wait of
    /// its own (its software task runs to completion, and a high-priority task
    /// that blocked would starve every level below it), and the boot worker's
    /// park is bounded by its own band only (`next_timer_deadline_us`),
    /// so without that timer a higher band's due timer would wait out the boot
    /// level's whole idle park.
    pub fn next_timer_deadline_of_level_us(&self, level: u8) -> Option<u64> {
        self.next_timer_deadline_in_us(self.band_slots(level, super::scheduler::Band::ALL))
    }

    /// phase-509 P9b item 3 -- [`Self::next_timer_deadline_us`] over the
    /// timers in `mask`'s slots.
    pub(crate) fn next_timer_deadline_in_us(
        &self,
        mask: super::slot_mask::SlotMask,
    ) -> Option<u64> {
        let arena_ptr = self.arena.as_ptr() as *const u8;
        let mut soonest: Option<u64> = None;
        for (i, meta) in self.entries.iter().enumerate() {
            let Some(meta) = meta else { continue };
            if i < MAX_CALLBACK_SLOTS && !mask.test(i) {
                continue;
            }
            // phase-509 P9b item 2 -- not a timer running in another worker's
            // window: its header is that worker's while it runs, and a
            // running timer is not the one to wait for.
            if !matches!(meta.kind, EntryKind::Timer) || Self::slot_held(self.slot_tags, i) {
                continue;
            }
            // SAFETY: a Timer entry's arena slot holds a `TimerEntry<F>`, whose
            // leading layout is `TimerHeader` — the same projection
            // `audit_spin_quantization` relies on.
            let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
            if header.cancelled || header.period_us == 0 {
                continue;
            }
            if header.oneshot && header.fired {
                continue;
            }
            // Issue 1321 — the park is WALL microseconds, so only a timer
            // whose own clock runs in them may bound it.
            if !header.clock_source.remaining_is_wall_time() {
                continue;
            }
            // Already due: the bound is zero, and no other timer can beat it.
            let remaining = header.period_us.saturating_sub(header.elapsed_us);
            soonest = Some(match soonest {
                Some(cur) => cur.min(remaining),
                None => remaining,
            });
            if remaining == 0 {
                break;
            }
        }
        soonest
    }

    fn audit_spin_quantization(&mut self, spin_us: u64) {
        self.spin_quantized_timers(spin_us, |period_us, early_us, late_us| {
            nros_log::log_warn!(
                nros_log::get_logger("nros"),
                "timer period {} us is not a multiple of the {} us spin period: activations will alternate between {} us and {} us (mean cadence preserved)",
                period_us,
                spin_us,
                early_us,
                late_us
            );
        });
    }

    /// Each timer the executor's own worker runs whose period `spin_us`
    /// quantizes, as `(period_us, early_us, late_us)`. Split out of
    /// [`Self::audit_spin_quantization`], which only logs, so the choice of
    /// timers can be asserted.
    ///
    /// Issue 2050 -- only the timers in the worker's own band
    /// ([`Self::band_slots`], the same mask its pass dispatches from). In a
    /// level runner the executor's own worker is the boot level, paced at the
    /// boot level's spin period, while a spawned level's timers run on that
    /// level's band worker, whose park is bounded by its next timer deadline.
    /// Auditing every timer judged a 1 ms timer on a spawned level against a
    /// 10 ms boot spin it never ran under.
    pub(crate) fn spin_quantized_timers(&self, spin_us: u64, mut f: impl FnMut(u64, u64, u64)) {
        if spin_us == 0 {
            return;
        }
        let mask = self.band_slots(self.worker.level, self.worker.band);
        let arena_ptr = self.arena.as_ptr() as *const u8;
        for (i, meta) in self.entries.iter().enumerate() {
            let Some(meta) = meta.as_ref() else {
                continue;
            };
            if i < MAX_CALLBACK_SLOTS && !mask.test(i) {
                continue;
            }
            if !matches!(meta.kind, EntryKind::Timer) || Self::slot_held(self.slot_tags, i) {
                continue;
            }
            // SAFETY: a Timer entry's arena slot holds a `TimerEntry<F>`,
            // whose leading layout is `TimerHeader`.
            let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
            let period_us = header.period_us;
            let Some((early_us, late_us)) =
                spin_quantization_span(header.clock_source, period_us, spin_us)
            else {
                continue;
            };
            f(period_us, early_us, late_us);
        }
    }

    /// Whether the executor logs each violation as it is
    /// detected (the default).
    ///
    /// Turn this off in an application that reports violations its own
    /// way via [`Self::drain_violations`]; the ring is unaffected
    /// either way.
    pub fn set_report_violations(&mut self, enabled: bool) {
        self.violations.report = enabled;
    }

    /// The drain-and-report hook: at the end of every spin,
    /// drain the ring and log each entry with its sequence number and the
    /// `total` / `dropped` counters (`contract violation #N: <rule> <fqn>
    /// measured=.. declared=.. (total=.. dropped=..)`).
    ///
    /// While on it REPLACES the log line at detection, so one verdict is one
    /// line, and an application that wanted to drain the ring itself sees an
    /// empty one. The generated C/C++ entries turn it on when the image sets
    /// `CONFIG_NROS_VIOLATION_DRAIN_REPORT` (off by default). The trace marker
    /// (`callback_trace::MARKER_VIOLATION`) and the SWD record do not depend
    /// on it: both are written at detection.
    pub fn set_violation_drain_report(&mut self, enabled: bool) {
        self.violations.drain_report = enabled;
    }

    /// Violations evicted from the full ring
    /// before any drain took them.
    ///
    /// The ring keeps the LATEST `MAX_VIOLATIONS`, so non-zero means the
    /// OLDEST verdicts were lost, never the newest. (Before, a full
    /// ring refused the push, which kept the first verdicts since boot and
    /// lost every later one.)
    pub fn violations_dropped(&self) -> u32 {
        self.violations.counts.dropped
    }

    /// Contract violations this executor stored since boot
    /// (wrapping). The newest entry in the ring is number `violations_total()`;
    /// `total - dropped - pending` is how many drains have taken.
    pub fn violations_total(&self) -> u32 {
        self.violations.counts.total
    }

    /// Drain pending contract violations, OLDEST first.
    /// Draining clears the ring. Call between spins, never from a callback.
    pub fn drain_violations(&mut self, mut f: impl FnMut(&super::monitor::Violation)) {
        self.violations.drain(|_, v| f(v));
    }

    /// [`Self::drain_violations`] with each entry's sequence number (1-based,
    /// per executor; the same number the drain-and-report line and the trace
    /// marker carry), so a reader can tell a gap from a quiet interval.
    pub fn drain_violations_numbered(&mut self, f: impl FnMut(u32, &super::monitor::Violation)) {
        self.violations.drain(f);
    }

    /// Choose when this executor's contract monitors arm,
    /// overriding the build default (`NROS_MONITOR_ARM_ON_CALL`,
    /// `NROS_MONITOR_ARM_GRACE_MS`). Call before the first spin (an
    /// `arm_monitors` made before it is undone by this); after the first spin
    /// an executor that already armed stays armed.
    ///
    /// `on_call`: wait for [`Self::arm_monitors`] or
    /// [`super::monitor::request_monitor_arming`] (`rclc_monitors_arm()`).
    /// `grace_ms`: arm anyway that long after the first spin (0 = never by
    /// deadline; with `on_call == false`, 0 means "at the first spin").
    pub fn set_monitor_arming(&mut self, on_call: bool, grace_ms: u32) {
        let v = &mut self.violations.counts;
        v.arm_on_call = on_call;
        v.arm_grace_ms = grace_ms;
        if !v.spun {
            // Before the first spin, "armed" is just the policy's answer (no
            // rule has run yet); the first spin counts the arming once.
            v.armed = super::monitor::MonitorArming { on_call, grace_ms }.armed_at_first_spin();
        }
    }

    /// The application says its start-up is over: this
    /// executor's monitors start judging now. Idempotent.
    ///
    /// Judgement restarts at arming: every rate/age/silence window reopens,
    /// a latency or age measured before arming is discarded, the release-
    /// jitter statistics are cleared (so the figure after RUN is RUN's), and a
    /// stack low-water mark already past the declared minimum is reported
    /// again, because stack depth reached at start-up is a real fault, not
    /// start-up noise.
    pub fn arm_monitors(&mut self) {
        self.arm_now("the application armed them");
    }

    /// Whether this executor's monitors are armed.
    pub fn monitors_armed(&self) -> bool {
        self.violations.counts.armed
    }

    /// Verdicts reached before the monitors armed: counted,
    /// never stored, logged, sunk or traced.
    pub fn violations_suppressed_before_arm(&self) -> u32 {
        self.violations.counts.suppressed_before_arm
    }

    fn arm_now(&mut self, why: &str) {
        if self.violations.counts.armed {
            return;
        }
        self.violations.counts.armed = true;
        for st in self.monitor_states.iter_mut() {
            *st = super::monitor::MonitorState::default();
        }
        for st in self.age_states.iter_mut() {
            *st = super::monitor::AgeState::default();
        }
        for spec in self.monitor_table.iter() {
            spec.cell
                .max_latency_us
                .store(0, core::sync::atomic::Ordering::Relaxed);
        }
        // phase10-B3 -- a take waiting since start-up is not a route of RUN's.
        super::monitor::route_reset(self.monitor_table);
        for spec in self.age_table.iter() {
            spec.cell
                .max_age_ms
                .store(0, core::sync::atomic::Ordering::Relaxed);
            spec.cell
                .takes
                .store(0, core::sync::atomic::Ordering::Relaxed);
            spec.cell
                .arrivals
                .store(0, core::sync::atomic::Ordering::Relaxed);
        }
        self.clear_release_jitter_stats();
        self.worker.stack_headroom_reported = usize::MAX;
        self.worker.stack_headroom_last_check_us = None;
        // Counted once per executor: here once it has spun, else by the first
        // spin (which counts an executor that is armed by then either way).
        #[cfg(nros_boot_report)]
        if self.violations.counts.spun {
            super::monitor::NROS_VIOLATION_RECORD
                .armed
                .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        nros_log::log_info!(
            nros_log::get_logger("nros"),
            "contract monitors armed ({}); {} verdict(s) before arming suppressed",
            why,
            self.violations.counts.suppressed_before_arm
        );
    }

    /// phase-474 I2 -- once per spin, before any rule runs: note the first
    /// spin, and arm when the policy says so.
    fn update_monitor_arming(&mut self, now_us: Option<u64>) {
        // Milliseconds in a wrapping `u32`, like the silence rule's lease
        // (`AgeState::last_take_ms`): this state is inline in the `Executor`
        // value, whose size is budgeted (issue 0961).
        let now_ms = now_us.map(|us| (us / 1_000) as u32);
        let v = &mut self.violations.counts;
        if !v.spun {
            v.spun = true;
            v.first_spin_ms = now_ms.unwrap_or(0);
            if v.armed {
                // Armed from the start (the default), or by a call made before
                // the first spin: count it in the record so a reader sees how
                // many executors are judging.
                #[cfg(nros_boot_report)]
                super::monitor::NROS_VIOLATION_RECORD
                    .armed
                    .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                return;
            }
            if (super::monitor::MonitorArming {
                on_call: v.arm_on_call,
                grace_ms: v.arm_grace_ms,
            })
            .armed_at_first_spin()
            {
                self.arm_now("at the first spin");
                return;
            }
        }
        if v.armed {
            return;
        }
        if super::monitor::arm_requests() != v.arm_requests_seen {
            self.arm_now("the application asked: rclc_monitors_arm");
            return;
        }
        let grace_ms = v.arm_grace_ms;
        if grace_ms == 0 {
            return;
        }
        match now_ms {
            Some(now) if now.wrapping_sub(v.first_spin_ms) >= grace_ms => {
                self.arm_now("the grace period after the first spin elapsed");
            }
            // No clock: a grace period cannot elapse, and waiting forever would
            // leave the image unmonitored. Arm rather than guess a duration.
            None if !v.arm_on_call => {
                self.arm_now("no clock to time the grace period");
            }
            _ => {}
        }
    }

    /// Hand every stored violation to `sink`, beside the log line
    /// (the floor every image keeps) and the ring push.
    ///
    /// Not at detection any more: the verdict is queued and
    /// leaves from `Executor::flush_violation_reports` at the end of a spin with
    /// slack, so the report never costs the dispatch it judges.
    ///
    /// Before this nothing in a generated image drained the ring, so the log
    /// line was the only output and `/diagnostics` stayed silent on every C
    /// and C++ road. A report point the RUNTIME owns reaches every road at
    /// once — every board's spin loop goes through the executor — where one
    /// per entry template would have to be rebuilt for each board runner. The
    /// ring is still filled, so an application (or a fixture) that drains it
    /// with [`Self::drain_violations`] sees exactly what it did before.
    /// `None` removes the sink.
    ///
    /// # Safety
    /// `ctx` must stay valid for every call of the sink until it is replaced
    /// or this executor is dropped (see [`super::monitor::ViolationSink`]).
    pub unsafe fn set_violation_sink(
        &mut self,
        sink: Option<(super::monitor::ViolationSink, *mut core::ffi::c_void)>,
    ) {
        self.violations.sink = sink.map(|(f, ctx)| (f, ctx as usize));
        if self.violations.sink.is_none() {
            // Nothing is left to send them to.
            self.violations.reports.pending.clear();
            self.violations.reports.since_us = None;
        }
    }

    /// phase-474 I7 -- hand the queued verdicts to the sink, if this is a slot
    /// for it. Called at the end of every spin, after its dispatches and its
    /// rules, so the report never runs inside the tick being judged.
    ///
    /// A slot is a spin end whose next timer is due no sooner than the last
    /// report took (`ReportQueue::last_cost_us`; 0 before the first report, so
    /// the first goes at the first spin end with no timer already due), or
    /// any spin end once the oldest pending verdict has waited
    /// [`REPORT_DEFER_MAX_US`](super::monitor::REPORT_DEFER_MAX_US). Without a
    /// clock there is nothing to measure slack with, so every spin end is a
    /// slot. The sink takes as many as it coalesces into one message; the rest
    /// wait for the next slot.
    ///
    /// The time the sink takes is the reporter's own and is stated by
    /// [`Self::violation_report_cost_us`]; the release-jitter rule does not
    /// charge it to the spin's cadence (it is not a late release of any
    /// application work), which is what used to turn one verdict into a
    /// `release-jitter-runtime` verdict of its own on the safety island.
    pub(crate) fn flush_violation_reports(&mut self) {
        let Some((sink, ctx)) = self.violations.sink else {
            return;
        };
        if self.violations.reports.pending.is_empty() {
            return;
        }
        let now = self.now_us();
        if let Some(now) = now {
            let since = *self.violations.reports.since_us.get_or_insert(now);
            let overdue = now.saturating_sub(since) >= super::monitor::REPORT_DEFER_MAX_US;
            let cost = self.violations.reports.last_cost_us as u64;
            let slack = match self.next_timer_deadline_us() {
                None => true,
                Some(remaining) => remaining > 0 && remaining >= cost,
            };
            if !slack && !overdue {
                return;
            }
        }
        // SAFETY: `Executor::set_violation_sink`'s contract -- `ctx` is valid
        // for every call until the sink is replaced or the executor dropped.
        let taken = unsafe {
            sink(
                ctx as *mut core::ffi::c_void,
                &self.violations.reports.pending[..],
            )
        };
        let q = &mut self.violations.reports;
        if taken == 0 {
            // The sink counted its failure; drop the oldest so a report that
            // can never be sent does not stall the queue. It stays in the ring
            // and the record.
            q.pending.remove(0);
            q.failed = q.failed.saturating_add(1);
        } else {
            let n = taken.min(q.pending.len());
            for _ in 0..n {
                q.pending.remove(0);
            }
        }
        q.since_us = None;
        if let (Some(t0), Some(t1)) = (now, self.now_us()) {
            let q = &mut self.violations.reports;
            let cost = t1.saturating_sub(t0);
            q.last_cost_us = cost.min(u32::MAX as u64) as u32;
            q.max_cost_us = q.max_cost_us.max(q.last_cost_us);
            q.debt_us = q.debt_us.saturating_add(cost);
        }
    }

    /// What handing verdicts to the violation sink has cost
    /// this executor: `(last_us, max_us, pending, overflowed)`. `overflowed`
    /// counts verdicts evicted from the report queue by newer ones before a
    /// slot came (they are still in the ring and the SWD record).
    pub fn violation_report_cost_us(&self) -> (u32, u32, usize, u32) {
        let q = &self.violations.reports;
        (q.last_cost_us, q.max_cost_us, q.pending.len(), q.overflowed)
    }

    /// THE monotonic-µs read. phase-359 W4 — every consumer goes through here.
    ///
    /// Before this there were FIVE spellings of "what time is it": this one,
    /// ~~`last_spin_end: Instant`~~, and two ad-hoc `static EPOCH: OnceLock<Instant>`
    /// blocks — plus `PlatformClock`, which nothing called because `Executor` is
    /// deliberately non-generic and the trait's methods are associated fns.
    ///
    /// `None` means no clock is available (no_std with no injected hook).
    /// Callers must degrade, not guess: a missing clock is why the sporadic
    /// refill and the major-frame phase behaved differently on no_std.
    fn now_us(&mut self) -> Option<u64> {
        self.clock_us_fn.map(|clock| clock())
    }

    /// Run the rate/latency/age checks over the baked tables (single
    /// branch each when empty).
    fn run_contract_monitors(&mut self) {
        if !self.monitor_table.is_empty()
            && let Some(now_us) = self.now_us()
        {
            {
                for (i, spec) in self
                    .monitor_table
                    .iter()
                    .take(super::monitor::MAX_MONITORS)
                    .enumerate()
                {
                    if let Some(v) =
                        super::monitor::check_rate(spec, &mut self.monitor_states[i], now_us)
                    {
                        self.violations.record(v);
                    }
                    if let Some(v) =
                        super::monitor::check_latency(spec, &mut self.monitor_states[i])
                    {
                        self.violations.record(v);
                    }
                }
            }
        }
        if !self.age_table.is_empty() {
            // phase-462 W2 -- the age loop needs the clock now: `silence-runtime`
            // judges how long an endpoint has taken NOTHING, and `None` (a
            // build with no clock) makes that rule abstain rather than guess.
            // Read before the loop because the borrow of `age_states` below
            // outlives the `&mut self` the reader wants.
            let now_us = self.now_us();
            for (i, spec) in self
                .age_table
                .iter()
                .take(super::monitor::MAX_AGE_MONITORS)
                .enumerate()
            {
                if let Some(v) = super::monitor::check_age(spec, &mut self.age_states[i], now_us) {
                    self.violations.record(v);
                }
            }
        }
        // phase-462 W3b -- the hazard observer reads the verdict STATE the rows
        // above just updated, so it runs after them and on the same tick.
        if !self.hazard_table.is_empty()
            && let Some(now_us) = self.now_us()
        {
            let now_ms = (now_us / 1_000) as u32;
            // phase-462 W3c -- a detected hazard whose reacting path states a
            // `safe_state` asks the reaction hook to start it, once per
            // detection. Not before arming: a start-up verdict is only
            // counted (phase-474 I2), and it starts nothing either.
            let hook = self.reaction_hook.filter(|_| self.violations.counts.armed);
            // play_launch phase 96 W4.2 -- the mode this executor judges by
            // says which rung of each hazard's ladder is active.
            let mode = self.mode_applied;
            let violations = &mut self.violations;
            for (row, spec) in self.hazard_table.iter().enumerate() {
                super::monitor::check_hazard(
                    spec,
                    self.monitor_table,
                    &self.monitor_states,
                    &self.age_states,
                    mode,
                    now_ms,
                    |v| {
                        if v.rule == "hazard-detected" && spec.reaction_id != 0 {
                            call_hazard_reaction(hook, spec, row, &v, now_us);
                        }
                        violations.record(v);
                    },
                );
            }
        }
        self.check_route_deadlines();
    }

    /// phase-503 — `route-deadline-runtime`: every pending supervised route
    /// past `take + route_deadline_ms` is reported (once until a route is
    /// within budget again) and its reaction requested through the hook.
    /// Runs right after the park, whose bound includes the earliest due time
    /// ([`WakeSourceId::RouteDeadline`]), so a route whose output never comes
    /// is judged within one park granule of its deadline. A callback that does
    /// not return holds this check too: that is `MECHANISM_TIMER`'s case.
    fn check_route_deadlines(&mut self) {
        let table = self.monitor_table;
        if table.is_empty() || !super::monitor::route_deadline_active(table) {
            return;
        }
        let Some(now_us) = self.now_us() else {
            return;
        };
        // Start-up is not RUN (phase-474 I2): before arming a verdict is only
        // counted, and no reaction is requested for it either.
        let hook = self.reaction_hook.filter(|_| self.violations.counts.armed);
        let violations = &mut self.violations;
        super::monitor::route_overdue(table, now_us, |row, v, first| {
            call_route_reaction(hook, table, row, &v, now_us);
            if first {
                violations.record(v);
            }
        });
    }

    /// Report activations dropped by
    /// [`TimerOverrunPolicy::Skip`](super::arena::TimerOverrunPolicy)
    /// since the last check.
    ///
    /// Unlike the rate/age/latency rules this needs no baked spec table:
    /// every periodic timer counts its own overruns, and a dropped
    /// activation is a contract failure for any declared period. It runs
    /// on the same tick so violations land in the same ring the entry
    /// glue drains.
    /// Declare the minimum stack headroom this executor's thread must keep,
    /// in bytes. `0` (the default) disables the `stack-headroom-runtime`
    /// rule.
    ///
    /// Set by the entry that spawned the thread, because it is the only
    /// party that knows what stack it handed over: the executor never sees
    /// `stack_bytes`, and no portable query returns a task's total stack, so
    /// neither an absolute floor nor a percentage can be inferred here.
    /// Declare how often this executor's loop intends to come round, in
    /// microseconds. `0` (the default) falls back to the `spin_once` timeout.
    ///
    /// Needed because a driver's pacing and its blocking bound are separate
    /// numbers. nros-cpp's sched task loops sleep `spin_period_us` between spins but
    /// pass a fixed 10 ms timeout, so the release-jitter rule judged every
    /// sched task against 10 ms regardless of what the contract declared -- too lax
    /// for a 1 ms sched task and far too strict for a 30 ms one.
    ///
    /// This also says the CALLER paces the loop (a sleep finer than the
    /// park), so the measurement is reported at 1 us. A loop paced by the
    /// `spin_once` wait itself declares with
    /// [`Self::set_spin_nominal_wait_paced_us`] instead.
    pub fn set_spin_nominal_us(&mut self, us: u64) {
        self.spin_nominal_declared_us = us;
        self.spin_nominal_wait_paced = false;
    }

    /// Declare the loop's cadence, in microseconds, for a
    /// loop paced by the `spin_once` wait itself. `0` withdraws it.
    ///
    /// [`Self::set_spin_nominal_us`] couples two facts: the period to judge
    /// against, and that the caller paces the loop with its own sleep. A loop
    /// like `for (;;) spin_once(period_ms)` has the first without the second.
    /// Declaring through the coupled setter would report its jitter at 1 us
    /// when the park it waits on is tick-granular (a failure seen in practice); not
    /// declaring at all makes the timeout the period, which is wrong whenever
    /// the timeout is not the period (a cadence that is not whole
    /// milliseconds, or one raised to a floor).
    ///
    /// Here the cadence is the period of the release grid that a
    /// `spin_once(timeout)` loop already runs on, and the timeout stays a
    /// bound on each wait. The jitter is judged at grid releases and reported
    /// at the park granularity.
    pub fn set_spin_nominal_wait_paced_us(&mut self, us: u64) {
        self.spin_nominal_declared_us = us;
        self.spin_nominal_wait_paced = us != 0;
    }

    pub fn set_min_stack_headroom_bytes(&mut self, bytes: usize) {
        self.worker.min_stack_headroom_bytes = bytes;
        // phase-436 E4 — a new bound is checked on the next spin, not up to an
        // interval later.
        self.worker.stack_headroom_last_check_us = None;
        // phase-436 E3 — `check_stack_headroom_rule` treats a 0 from the port as
        // "not instrumented" and skips, which is right for the rule and wrong
        // for the reader: an armed rule that can never judge reports nothing,
        // exactly like one that judged and found the stack healthy. Ask the
        // port once, here. Entries set the bound at boot on the thread it
        // describes, so the answer is about the right stack and the warning
        // lands once per sched task, next to the sched task's other boot lines.
        // phase-436 E5 -- "does the port answer at all?" needs one byte, not
        // the whole unused region the full query would scan.
        self.worker.stack_headroom_blind =
            bytes != 0 && nros_platform_api::stack_unused_bytes_upto(1) == 0;
        if self.worker.stack_headroom_blind {
            nros_log::log_warn!(
                nros_log::get_logger("nros"),
                "stack-headroom-runtime: a {} B minimum is set but this port reports no stack \
                 data, so the rule will never check (Zephyr: enable CONFIG_INIT_STACKS)",
                bytes
            );
        }
    }

    /// Whether `stack-headroom-runtime` is armed on a port that
    /// cannot measure, and so will never report a violation.
    ///
    /// `true` means the rule's silence is not evidence of headroom. Zephyr
    /// answers only with `CONFIG_INIT_STACKS && CONFIG_THREAD_STACK_INFO`;
    /// POSIX never does.
    pub fn stack_headroom_blind(&self) -> bool {
        self.worker.stack_headroom_blind
    }

    /// Report a spin thread that has come closer to the end of its stack
    /// than `set_min_stack_headroom_bytes` allows.
    ///
    /// Runs on the same tick as the other rules and feeds the same ring.
    /// Queries the port at most once per `STACK_HEADROOM_CHECK_INTERVAL_US`
    /// (phase-436 E4): on a painted Zephyr stack the full query scans every
    /// unused byte, so an every-spin query put that scan inside the control
    /// loop. Since E5 the query is capped at the declared minimum, so a scan
    /// reads at most that many bytes.
    /// Nothing at all when no minimum was declared.
    fn check_stack_headroom_rule(&mut self) {
        if self.worker.min_stack_headroom_bytes == 0 {
            return;
        }
        self.worker.stack_headroom_spins_since_check = self
            .worker
            .stack_headroom_spins_since_check
            .saturating_add(1);
        let now_us = self.now_us();
        if !super::monitor::stack_headroom_check_due(
            now_us,
            self.worker.stack_headroom_last_check_us,
            self.worker.stack_headroom_spins_since_check,
        ) {
            return;
        }
        self.worker.stack_headroom_last_check_us = Some(now_us.unwrap_or(0));
        self.worker.stack_headroom_spins_since_check = 0;
        self.worker.stack_headroom_checks = self.worker.stack_headroom_checks.saturating_add(1);
        // phase-436 E5 -- the CAPPED query. The rule only asks whether
        // `min_stack_headroom_bytes` are unused, and a port that scans for
        // paint answers that by reading those bytes alone. Below the cap the
        // answer is the exact headroom, which is what a breach reports, so
        // no second, full scan is needed. E4's throttle still applies.
        let unused =
            nros_platform_api::stack_unused_bytes_upto(self.worker.min_stack_headroom_bytes);
        // 0 means the port does not instrument stacks, not that the stack is
        // full. Reporting a violation there would be a fault invented from an
        // absence of data.
        if unused == 0 {
            return;
        }
        if let Some(v) = super::monitor::check_stack_headroom(
            unused,
            self.worker.min_stack_headroom_bytes,
            &mut self.worker.stack_headroom_reported,
        ) {
            self.violations.record(v);
        }
    }

    /// AUTOSAR-style ALIVE supervision: report a SchedContext that produced
    /// no dispatch at all over a full window while declaring a period.
    ///
    /// Every other rule here fires when something happens and is wrong. This
    /// one fires when nothing happens, which is the failure a watchdog
    /// exists for and the one `rate-hierarchy-runtime` cannot see: that rule
    /// counts publishes on an endpoint, so a callback that stops firing while
    /// its topic is published from elsewhere leaves it satisfied.
    fn check_alive_supervision(&mut self) {
        let Some(now_us) = self.now_us() else {
            // No clock, no windows. Silence here is honest: the rule cannot
            // tell a stalled context from a fast one without time.
            return;
        };
        let n = self.alive_slots.len().min(self.sched_contexts.len());
        for i in 0..n {
            let period_us = match self.sched_contexts[i].as_ref() {
                Some(sc) => sc.period_us.get().map(|nz| nz.get() as u64).unwrap_or(0),
                None => continue,
            };
            let slot = &mut self.alive_slots[i];
            if let Some(v) =
                super::monitor::check_alive(period_us, slot.dispatches, &mut slot.state, now_us)
            {
                self.violations.record(v);
            }
        }
    }

    /// Issue 0515 — report a spin wake a whole period late.
    ///
    /// Runs on the same tick as `check_timer_overruns` and feeds the same
    /// ring, so the entry glue drains it with the other rules and no caller
    /// needs to know this one exists. Like that rule it needs no spec table:
    /// the bound is the spin period the caller already passes in.
    fn check_release_jitter_rule(&mut self) {
        let (max_us, _late, _total) = self.release_jitter();
        let period_us = self.spin_nominal_us;
        if let Some(v) =
            super::monitor::check_release_jitter(max_us, &mut self.jitter_reported_us, period_us)
        {
            self.violations.record(v);
        }
    }

    fn check_timer_overruns(&mut self) {
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        for i in 0..self.entries.len() {
            let Some(meta) = self.entries[i].as_ref() else {
                continue;
            };
            // phase-509 P9b item 2 -- a timer whose callback runs in another
            // worker's window is that worker's to touch; its overrun is
            // reported by the next pass that finds it idle.
            if !matches!(meta.kind, EntryKind::Timer) || Self::slot_held(self.slot_tags, i) {
                continue;
            }
            // SAFETY: a Timer entry's arena slot holds a `TimerEntry<F>`,
            // which shares its leading layout with `TimerHeader`. The
            // baseline lives in the header too, so this needs no state
            // parallel to `entries` (whose capacity is a runtime slice
            // length, not a const).
            let header = unsafe { &mut *(arena_ptr.add(meta.offset) as *mut TimerHeader) };
            if let Some(v) = super::monitor::check_timer_overrun(
                header.overruns,
                &mut header.overruns_reported,
                0,
            ) {
                self.violations.record(v);
            }
        }
    }

    /// Replace the DEFAULT scheduling context
    /// (slot 0, the SC every unbound callback dispatches through).
    ///
    /// The run_sched_tasks model runs one Executor per sched task, so a sched-task-wide
    /// scheduling policy (`[tasks.<t>] class/budget_us/period_us` and the
    /// TT window) is exactly "this executor's default SC". Boards call
    /// this once, before entity creation; explicit per-handle/per-group
    /// bindings still take precedence (they never resolve to slot 0).
    ///
    /// Sporadic-class SCs get the same sibling `SporadicState` the
    /// `create_sched_context` path builds, so budget refill/exhaustion
    /// applies to the default queue too.
    ///
    /// The new context's priority moves every callback bound to the default
    /// context at once. A callback group that has members on the default
    /// context AND on another context of the same level would be split
    /// across two levels by that move, so it is refused with
    /// [`NodeError::CallbackGroupSplit`] and nothing changes (the same rule
    /// as the per-callback binds). A move that takes every member of each
    /// group along is accepted.
    pub fn set_default_sched_context(
        &mut self,
        sc: super::sched_context::SchedContext,
    ) -> Result<(), NodeError> {
        self.context_change_split_guard(super::sched_context::SchedContextId(0), sc.priority)?;
        self.sched_contexts[0] = Some(sc);
        if matches!(sc.class, super::sched_context::SchedClass::Sporadic) {
            let budget = sc.budget_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX);
            let period = sc.period_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX);
            self.sporadic_states[0] =
                Some(super::sched_context::SporadicState::new(budget, period));
        } else {
            self.sporadic_states[0] = None;
        }
        Ok(())
    }

    // RFC-0150 S2.R12, the in-place half of `group_split_guard`: changing
    // context `sc`'s priority moves every slot bound to it, and only those.
    // That guard compares levels, not context ids, so two members of one
    // group may sit on two different contexts of one level (an EDF deadline
    // apart); moving one of those contexts alone would split them. Refused
    // when, after the change, any two live members of one group would be on
    // different levels; a change that moves each group whole is allowed.
    fn context_change_split_guard(
        &self,
        sc: super::sched_context::SchedContextId,
        to: super::sched_context::Priority,
    ) -> Result<(), NodeError> {
        let level_after = |i: usize| {
            if self.sched_context_bindings[i] == sc {
                to.dispatch_level(self.slot_tags[i].rank)
            } else {
                self.slot_level(i)
            }
        };
        let n = self.entries.len().min(self.slot_tags.len());
        for i in 0..n {
            let (group_node, group) = (self.slot_tags[i].group_node, self.slot_tags[i].group);
            if !self.same_group(i, group_node, group) {
                continue;
            }
            let level = level_after(i);
            for j in (i + 1)..n {
                if self.same_group(j, group_node, group) && level_after(j) != level {
                    return Err(NodeError::CallbackGroupSplit {
                        group: super::types::CallbackGroupRef(group),
                    });
                }
            }
        }
        Ok(())
    }

    /// Bind a registered callback to a scheduling context. The next
    /// `spin_once` cycle dispatches the callback through that SC's
    /// queue (FIFO bitmap or EDF heap).
    ///
    /// A callback of a callback group runs on the same dispatch level as the
    /// rest of its group, because sharing one level, and so one worker, is
    /// what keeps a mutually exclusive group's callbacks from running at the
    /// same time. A context whose priority would move this callback to
    /// another level than its group's other members is refused with
    /// [`NodeError::CallbackGroupSplit`] and changes nothing; move the whole
    /// group with [`Self::bind_group_sched`] instead. Another context of the
    /// same priority (an EDF deadline, a budget) is accepted.
    pub fn bind_handle_to_sched_context(
        &mut self,
        handle: HandleId,
        sc_id: super::sched_context::SchedContextId,
    ) -> Result<(), NodeError> {
        let i = self.live_slot(handle);
        if i >= self.entries.len() {
            return Err(NodeError::InvalidSchedContextBinding);
        }
        if self.entries[i].is_none() {
            return Err(NodeError::InvalidSchedContextBinding);
        }
        let sc_idx = sc_id.0 as usize;
        if sc_idx >= self.sched_contexts.len() || self.sched_contexts[sc_idx].is_none() {
            return Err(NodeError::InvalidSchedContextBinding);
        }
        let rank = self.slot_tags.get(i).map_or(0, |t| t.rank);
        self.group_split_guard(i, rank, sc_id)?;
        self.sched_context_bindings[i] = sc_id;
        Ok(())
    }

    /// Bind the contract rank of one registered callback: it then dispatches
    /// at `rank` (0 is the most urgent) inside its sched context's bucket.
    /// Registration gives a callback its group's rank (or its node's); this
    /// changes one callback afterwards.
    ///
    /// Every member of a callback group shares one rank, so that the group
    /// stays on one dispatch level and one worker (which is what makes a
    /// mutually exclusive group exclusive). A rank that differs from the rank
    /// of the callback's group siblings is refused with
    /// [`NodeError::CallbackGroupSplit`] and changes nothing: move the whole
    /// group with [`Self::bind_group_rank`]. A callback alone in its group, or
    /// registered without a node, takes any rank.
    ///
    /// [`NodeError::InvalidSchedContextBinding`] for a handle that names no
    /// live callback.
    pub fn bind_callback_rank(&mut self, handle: HandleId, rank: u8) -> Result<(), NodeError> {
        let i = self.live_slot(handle);
        if self.entries.get(i).is_none_or(|e| e.is_none()) {
            return Err(NodeError::InvalidSchedContextBinding);
        }
        let sc = self.sched_context_bindings[i];
        self.group_split_guard(i, rank, sc)?;
        self.slot_tags[i].rank = rank;
        Ok(())
    }

    // RFC-0150 S2.R12 -- every member of a mutually exclusive callback group
    // takes one level (and one core: one executor's workers share no group,
    // so the level is the whole question here). The executor does not check a
    // group when it dispatches: a group is exclusive only because its members
    // share one level and so one worker. v1 treats EVERY group as mutually
    // exclusive (a declared Reentrant type is recorded, not enforced), and an
    // entity created without a group is in its node's default group, which is
    // mutually exclusive too.
    //
    // The invariant this guard keeps: all registered members of one group hold
    // the same RANK and the same dispatch LEVEL. Rank too, not just level: a
    // Critical or BestEffort context ignores rank, so members could otherwise
    // drift apart in rank there and split the moment the group is moved to
    // Normal. How a group gets its level, whatever order its members register
    // in, is `apply_node_default_sched`'s merge (the most urgent wins). The
    // ONE guard for both per-callback binds (`bind_callback_rank`,
    // `bind_handle_to_sched_context`): a change to ONE member that would leave
    // it at another rank or level than any sibling is refused, never applied
    // and never propagated to the siblings behind the caller's back. Moving a
    // whole group is `bind_group_rank` / `bind_group_sched`.
    fn group_split_guard(
        &self,
        slot: usize,
        rank: u8,
        sc: super::sched_context::SchedContextId,
    ) -> Result<(), NodeError> {
        let Some(tag) = self.slot_tags.get(slot) else {
            return Ok(());
        };
        if tag.group_node == super::types::SlotTag::NO_GROUP_NODE {
            return Ok(());
        }
        let level = self.level_of(sc, rank);
        for j in 0..self.entries.len() {
            if j == slot || !self.same_group(j, tag.group_node, tag.group) {
                continue;
            }
            if self.slot_tags[j].rank != rank || self.slot_level(j) != level {
                return Err(NodeError::CallbackGroupSplit {
                    group: super::types::CallbackGroupRef(tag.group),
                });
            }
        }
        Ok(())
    }

    /// Whether `slot` holds a live entity of group `group` on node
    /// `group_node` (both as `SlotTag` holds them).
    fn same_group(&self, slot: usize, group_node: u8, group: u8) -> bool {
        group_node != super::types::SlotTag::NO_GROUP_NODE
            && self.entries.get(slot).is_some_and(|e| e.is_some())
            && self
                .slot_tags
                .get(slot)
                .is_some_and(|t| t.group_node == group_node && t.group == group)
    }

    /// The name of group id `group` (`SlotTag::group`); empty for a node's
    /// default group.
    /// The name of a callback group a [`NodeError::CallbackGroupSplit`]
    /// refusal named: empty for a node's default group.
    pub fn callback_group_name(
        &self,
        group: super::types::CallbackGroupRef,
    ) -> heapless::String<32> {
        self.group_name(group.0)
    }

    fn group_name(&self, group: u8) -> heapless::String<32> {
        if group == super::types::SlotTag::DEFAULT_GROUP {
            return heapless::String::new();
        }
        self.group_sched_table
            .get(group as usize - 1)
            .map(|e| e.2.clone())
            .unwrap_or_default()
    }

    /// Enable time-triggered dispatch by setting the
    /// executor's major-frame length. Once set, every `spin_once`
    /// cycle gates dispatch through each entry's bound SC's
    /// `tt_window_offset_us` / `tt_window_duration_us` fields:
    /// dispatch only fires when the current monotonic time falls
    /// inside the window `[off, off + duration) mod major_frame`.
    ///
    /// `major_frame_us = 0` disables the TT gate (default state).
    /// Setting a non-zero major frame after callbacks are already
    /// registered is allowed — TT gates take effect on the next
    /// `spin_once` cycle.
    pub fn register_time_triggered_dispatcher(&mut self, major_frame_us: u32) {
        self.major_frame_us = major_frame_us;
    }

    /// Apply a declarative cyclic schedule.
    ///
    /// One-shot helper that wraps the underlying primitives:
    /// validates the schedule (major_frame > 0, no overlapping
    /// windows, every window fits inside the major frame), sets the
    /// executor's major-frame length, then materialises one
    /// `SchedContext` per window with `class = TimeTriggered` +
    /// the window's offset / duration. Returns the per-window
    /// [`SchedContextId`](crate::executor::sched_context::SchedContextId) array so callers can immediately
    /// `bind_handle_to_sched_context(handle, sc_id)` for their
    /// subscription / timer handles.
    ///
    /// `N` is the schedule's *declared* maximum window count;
    /// `schedule.window_count` gates how many SCs are actually
    /// created. Unused trailing slots return
    /// `SchedContextId::default()` (sentinel — callers must respect
    /// `window_count`).
    pub fn apply_time_triggered_schedule<const N: usize>(
        &mut self,
        schedule: &super::sched_context::TimeTriggeredSchedule<N>,
    ) -> Result<
        [super::sched_context::SchedContextId; N],
        super::sched_context::TimeTriggeredScheduleError,
    > {
        schedule.validate()?;
        self.major_frame_us = schedule.major_frame_us;
        // SC slot 0 is the auto-created default; reusing it as a
        // sentinel for unused trailing slots is safe because the
        // caller respects `schedule.window_count`.
        let mut ids: [super::sched_context::SchedContextId; N] =
            [super::sched_context::SchedContextId(0); N];
        for (i, window) in schedule.windows[..schedule.window_count].iter().enumerate() {
            // TT is not a scheduling class (phase-482 W6 deleted the
            // `SchedClass::TimeTriggered` variant): it is a per-SC *window gate* on top of
            // the existing class-based dispatch (Fifo here keeps
            // the EDF / Sporadic budgets out of the picture for
            // pure cyclic schedules). The window-gate fields set
            // below are what `spin_once`'s 110.G runtime gate
            // actually reads.
            let sc = super::sched_context::SchedContext {
                tt_window_offset_us: super::sched_context::OptUs::from_us(window.offset_us),
                tt_window_duration_us: super::sched_context::OptUs::from_us(window.duration_us),
                ..super::sched_context::SchedContext::new_fifo()
            };
            ids[i] = self.create_sched_context(sc).map_err(|_| {
                super::sched_context::TimeTriggeredScheduleError::WindowCountOverflow
            })?;
        }
        Ok(ids)
    }

    /// Register an ISR-driven refill timer for an
    /// already-created Sporadic SC. The caller invokes their
    /// platform's `PlatformTimer::create_periodic` with the returned
    /// `Arc<AtomicSporadicState>` as `user_data` and the
    /// `atomic_sporadic_refill_thunk` as the callback, then hands
    /// the resulting platform handle to this method via
    /// `OpaqueTimerHandle::new(handle, destroy_fn)`.
    ///
    /// The Executor stores both the Arc and the handle so Drop can
    /// clean them up. Calling this on a non-Sporadic SC returns
    /// `Err(InvalidSchedContextBinding)`.
    #[cfg(feature = "alloc")]
    pub fn register_sporadic_timer(
        &mut self,
        sc_id: super::sched_context::SchedContextId,
        timer: OpaqueTimerHandle,
    ) -> Result<portable_atomic_util::Arc<super::sched_context::AtomicSporadicState>, NodeError>
    {
        let i = sc_id.0 as usize;
        if i >= self.sched_contexts.len() {
            return Err(NodeError::InvalidSchedContextBinding);
        }
        let sc = self.sched_contexts[i]
            .as_ref()
            .ok_or(NodeError::InvalidSchedContextBinding)?;
        if !matches!(sc.class, super::sched_context::SchedClass::Sporadic) {
            return Err(NodeError::InvalidSchedContextBinding);
        }
        let budget = sc.budget_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX);
        let period = sc.period_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX);
        let state = portable_atomic_util::Arc::new(super::sched_context::AtomicSporadicState::new(
            budget, period,
        ));
        self.sporadic_atomic_states[i] = Some((portable_atomic_util::Arc::clone(&state), timer));
        Ok(state)
    }

    /// Inspect a registered scheduling context.
    pub fn sched_context(
        &self,
        sc_id: super::sched_context::SchedContextId,
    ) -> Option<&super::sched_context::SchedContext> {
        self.sched_contexts.get(sc_id.0 as usize)?.as_ref()
    }

    /// Start a rclcpp-style Node builder for this
    /// Executor. The returned [`NodeBuilder`](super::node_record::NodeBuilder)
    /// is chainable:
    ///
    /// ```ignore
    /// let id = exec.node_builder("ingress")
    ///     .rmw("zenoh")
    ///     .locator("tcp/127.0.0.1:7447")
    ///     .sched(my_sc_id)
    ///     .build()?;
    /// ```
    ///
    /// For now the Node table is storage-only — all
    /// registered Nodes share the Executor's primary session. Per-
    /// Node session binding (the bridge feature) lands in Phase
    /// 104.C.3 when the session cache is wired.
    pub fn node_builder<'a, 'cfg>(
        &'a mut self,
        name: &'cfg str,
    ) -> super::node_record::NodeBuilder<'a, 'cfg, 's> {
        super::node_record::NodeBuilder {
            executor: self,
            name,
            namespace: None,
            rmw_name: None,
            locator: None,
            domain_id: None,
            sched: None,
            session_idx: None,
        }
    }

    /// Return the Node table (read accessor).
    pub fn nodes(&self) -> &[super::node_record::NodeRecord] {
        &self.nodes
    }

    /// Borrow a Node's metadata by id, returning `None` if the id
    /// is out of range.
    pub fn node(&self, id: super::node_record::NodeId) -> Option<&super::node_record::NodeRecord> {
        self.nodes.get(id.index())
    }

    /// An executor-borrowing node handle for the entity builders
    /// (`exec.node_mut(id).subscription(t)...` / `.create_subscription(...)`).
    /// A short-lived `&mut Executor` borrow — use one at a time; entity handles
    /// are owned and outlive it (see `Node`).
    /// The component registration frame, for the `nros`
    /// facade's declarative constructors. Not a user API.
    #[doc(hidden)]
    pub fn __component_frame(&self) -> Option<core::ptr::NonNull<()>> {
        self.component_frame
    }

    /// Install or clear the component registration frame.
    /// The caller guarantees the pointee outlives the installation.
    #[doc(hidden)]
    pub fn __set_component_frame(&mut self, frame: Option<core::ptr::NonNull<()>>) {
        self.component_frame = frame;
    }

    pub fn node_mut(&mut self, id: super::node_record::NodeId) -> super::node::Node<'_, 's> {
        super::node::Node::new(self, id)
    }

    // issue 0052
    /// Install the baked QoS-override table on one node. Every
    /// entity created on it AFTERWARDS folds the matching `(topic, role)`
    /// entries into its QoS, before the backend-compat check — so an override
    /// the active RMW cannot honour still errors loudly rather than silently
    /// downgrading.
    ///
    /// Called by the generated entry (`nros::main!` → the register seam) right
    /// after the node is created and before the component declares entities.
    /// Unknown `node_id` is a no-op.
    pub fn set_node_qos_overrides(
        &mut self,
        node_id: super::node_record::NodeId,
        overrides: &'static [super::node_record::QoSOverrideCode],
    ) {
        if let Some(r) = self.nodes.get_mut(node_id.index()) {
            r.qos_overrides = overrides;
        }
    }

    /// Phase 104.C.3 — resolve a session-slot index to a mutable
    /// session reference. Slot 0 = the Executor's primary session;
    /// slots 1..=N = the `extra_sessions` vec opened by
    /// `node_builder.rmw(name)` calls that named a backend
    /// different from the primary.
    pub(crate) fn session_at_mut(&mut self, idx: u8) -> Option<&mut session::ConcreteSession> {
        if idx == 0 {
            Some(&mut *self.session)
        } else {
            self.extra_sessions.get_mut((idx - 1) as usize)
        }
    }

    /// [`Self::session_at_mut`] plus a shared borrow of the remap table, for
    /// building a [`NodeHandle`] — which needs both at once, and gets them
    /// here as two disjoint field borrows rather than through two `&mut self`
    /// calls the borrow checker could not split.
    pub(crate) fn session_and_remaps_at_mut(
        &mut self,
        idx: u8,
    ) -> Option<(&mut session::ConcreteSession, RemapView<'_>)> {
        let remaps = RemapView {
            launch: self
                .launch_remaps
                .unwrap_or_else(super::launch_remap::launch_remaps),
            runtime: &self.remap_table[..self.remap_len],
        };
        let session = if idx == 0 {
            Some(&mut *self.session)
        } else {
            self.extra_sessions.get_mut((idx - 1) as usize)
        };
        session.map(|s| (s, remaps))
    }

    /// Phase 104.C.9.b — resolve the per-Node session for direct
    /// entity creation paths (C++ FFI publisher / subscription /
    /// service that bypass the `register_*_on` arena dispatch).
    /// Returns `None` when `node_id` is out of range or the Node's
    /// `session_idx` lands outside the executor's session table.
    pub(crate) fn node_session_mut(
        &mut self,
        node_id: super::node_record::NodeId,
    ) -> Option<&mut session::ConcreteSession> {
        let session_idx = self.nodes.get(node_id.index())?.session_idx;
        self.session_at_mut(session_idx)
    }

    /// Create a typed publisher bound to a node's session.
    /// Backs `node.publisher(t).typed::<M>().build()` on the
    /// executor-borrowing [`Node`](super::node::Node); the returned
    /// handle is owned and outlives the `Node`.
    pub fn create_publisher_on<M: crate::rmw_type_registry::MessageForRmw>(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        qos: QoSProfile,
    ) -> Result<crate::executor::handles::EmbeddedPublisher<M>, NodeError> {
        // RFC-0088 / phase-421 W1 — the message's declared format must be the
        // one the linked backend speaks. Universal: the const lives on
        // `RosMessage`, which `MessageForRmw` requires under every backend.
        crate::format_check::assert_message_format::<M>();
        // Phase 212.K.7.6.b — register `M`'s cyclonedds descriptor before
        // creating the underlying publisher handle. No-op for other RMWs.
        crate::rmw_type_registry::register_type::<M>()?;
        let handle = self.create_raw_publisher_handle_on(
            node_id,
            topic_name,
            <M as RosMessage>::TYPE_NAME,
            <M as RosMessage>::TYPE_HASH,
            qos,
            super::node::ProfileOrigin::Application,
            false,
        )?;
        // RFC-0052 W3b.4 — attach the contracted endpoint's counter cell.
        let monitor = self
            .monitor_table
            .iter()
            .find(|m| m.topic == topic_name)
            .map(|m| m.cell);
        Ok(crate::executor::handles::EmbeddedPublisher {
            handle,
            gate: self.publisher_gate(node_id),
            event_regs: crate::executor::handles::empty_event_regs(),
            monitor,
            epoch: self.epoch_us_fn,
            _phantom: PhantomData,
        })
    }

    /// Create a generic (type-erased) publisher bound to a
    /// node's session. Backs `node.publisher(t).generic(ty, hash).build()`;
    /// the bridge re-publishes through this handle on the dest session.
    pub fn create_publisher_raw_on(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
    ) -> Result<crate::executor::handles::EmbeddedRawPublisher, NodeError> {
        let handle = self.create_raw_publisher_handle_on(
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            super::node::ProfileOrigin::Application,
            false,
        )?;
        Ok(crate::executor::handles::EmbeddedRawPublisher {
            handle,
            gate: self.publisher_gate(node_id),
            arena: crate::executor::handles::TxArena::new(),
            event_regs: crate::executor::handles::empty_event_regs(),
            // Issue 1676 — attach the contracted endpoint's counter cell by
            // exact topic match against the installed table, the rule
            // `NodeHandle::create_publisher` applies. This is the publisher
            // the Rust component road creates, so without it no contracted
            // Rust publisher was ever counted.
            monitor: self.publisher_monitor_cell(topic_name),
        })
    }

    // RFC-0128 D3 / phase-554 W6.
    /// The gate a publisher of `node` holds: it
    /// follows the node's lifecycle state once the node is managed. A node not
    /// in the table gets none, and its publisher always sends.
    ///
    /// The gate reads the executor's node table, so a publisher that holds it
    /// must not publish after this executor is closed -- the same life as the
    /// RMW handle it sits beside. The C and C++ publishers take theirs here.
    pub fn publisher_gate(
        &self,
        node: super::node_record::NodeId,
    ) -> crate::lifecycle::PublisherGate {
        match self.nodes.get(node.index()) {
            Some(r) => {
                crate::lifecycle::PublisherGate::of(core::ptr::NonNull::from(&r.publish_gate))
            }
            None => crate::lifecycle::PublisherGate::none(),
        }
    }

    /// Shared prelude for the publisher-on-node paths: resolve the node's
    /// identity + session slot, build the [`TopicInfo`], validate QoS, and
    /// create the backend publisher handle. Mirrors
    /// `register_subscription_buffered_raw_on`'s session resolution so a
    /// bridge's source sub + dest pub agree on topic construction.
    // Issue 2956 -- `on_demand` is the eighth: the writer's put shape, which the
    // topic construction below must see, so it rides with the rest.
    #[allow(clippy::too_many_arguments)]
    fn create_raw_publisher_handle_on(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        origin: super::node::ProfileOrigin,
        on_demand: bool,
    ) -> Result<session::RmwPublisher, NodeError> {
        let (node_name, ns, session_idx, overrides) = {
            let r = self
                .nodes
                .get(node_id.index())
                .ok_or(NodeError::InvalidSchedContextBinding)?;
            (
                r.name.clone(),
                r.namespace.clone(),
                r.session_idx,
                r.qos_overrides,
            )
        };
        // Issue 2920 -- the runtime's own base profile is a preference, so it
        // is fitted to the backend FIRST; the overrides and the declared
        // contract folded on after it are what a person wrote, and those are
        // still refused below when the backend cannot honour them.
        let qos = match origin {
            super::node::ProfileOrigin::Application => qos,
            super::node::ProfileOrigin::Runtime => {
                let supported = Session::supported_qos_policies(
                    self.session_at_mut(session_idx)
                        .ok_or(NodeError::BackendMismatch)?,
                );
                super::node::fit_runtime_qos(qos, supported, "publisher", topic_name)
            }
        };
        // Issue 0052 — fold the node's baked overrides for this topic BEFORE
        // `validate_against`, so an override the backend cannot honour errors
        // loudly instead of being silently dropped.
        let qos = super::node_record::apply_qos_override_codes(
            qos,
            topic_name,
            nros_rmw::QoSOverrideRole::Publisher,
            overrides,
        );
        // Issue 2956 -- `on_demand` for the runtime's always-held writers,
        // which publish through `session::publish_on_demand`.
        let mut topic = TopicInfo::new(topic_name, type_name, type_hash)
            .with_domain(self.domain_id)
            .with_namespace(&ns)
            .with_on_demand(on_demand)
            // Only the runtime's own writers (`/rosout`, `/parameter_events`)
            // pass `ProfileOrigin::Runtime`, so it also names who created
            // this publisher.
            .with_runtime_created(matches!(origin, super::node::ProfileOrigin::Runtime));
        if !node_name.is_empty() {
            topic = topic.with_node_name(&node_name);
        }
        // issue 1608 -- the publisher half of the declared-QoS check, before
        // validation so a policy the contract raises this publisher to is one
        // the backend is asked about. See `declared_qos::honour_publisher`.
        let qos = crate::declared_qos::honour_publisher(topic.type_name, topic.name, qos)?;
        // The declared endpoint inventory: a publisher its node's contract
        // does not allow is refused here, before anything exists. Every
        // executor publisher path, and so every C and C++ executor publisher,
        // comes through this function; the runtime's own writers pass
        // `ProfileOrigin::Runtime` above and are exempt.
        let claim = crate::declared_inventory::admit(
            crate::declared_inventory::InventoryKind::Publisher,
            &topic,
            |source| self.resolve_entity_name_for(&node_name, &ns, source),
        )?;
        let session = self
            .session_at_mut(session_idx)
            .ok_or(NodeError::BackendMismatch)?;
        super::node::validate_qos_or_report(
            &qos,
            Session::supported_qos_policies(session),
            "publisher",
            topic_name,
        )?;
        let handle = session.create_publisher(&topic, qos).map_err(|e| {
            super::node::creation_refused(
                "publisher",
                topic.name,
                e,
                TransportError::PublisherCreationFailed,
            )
        })?;
        claim.keep();
        Ok(handle)
    }

    /// Phase 124.B.1 — install the executor's wake callback onto the
    /// primary session. Best-effort: backends that don't override
    /// `Session::set_wake_callback` (poll-only XRCE, bare-metal)
    /// ignore the call and continue to be drained on the executor's
    /// deadline-bound cv-wait boundary.
    ///
    /// `pub` for issue 1385, and for the same reason
    /// [`set_primary_identity`](Self::set_primary_identity) is: the three
    /// `Executor::open*` paths call this automatically, and a binding that
    /// builds its executor over a session it BORROWS
    /// ([`from_session_ptr_in`](Self::from_session_ptr_in)) reaches none of
    /// them, so it has to call it itself. `rclc_executor_init` is that
    /// binding, and until 1385 it did not — leaving `has_async_wake` false
    /// for the life of every C executor on every backend.
    ///
    /// Pairs with `clear_wake_signal`, which the
    /// executor runs from `close()` and from `drop`. A caller that installs
    /// owes nothing further: the teardown is the executor's.
    ///
    /// phase-436 — the backend's slot holds a `WakeFanout`
    /// and this executor JOINS it, so every executor over one session is woken
    /// by an arrival: the boot executor and each spawned sched task
    /// (`open_with_session*` now installs too), or several C executors over
    /// one support context. Idempotent. If the fan-out pool is exhausted the
    /// executor installs its own context directly, as before; if the entry's
    /// member table is full it joins nothing and reads as having no async
    /// wake, so it never parks on a wake nobody will signal.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn install_wake_signal_on_primary(&mut self) {
        use nros_rmw::Session as _;
        if self.wake_membership.is_some() {
            return;
        }
        let ctx = self.wake_ctx_ptr();
        // The fan-out key is the session's ADDRESS, needed whether or not the
        // session may be shared; nothing is read through it.
        let key = &*self.session as *const session::ConcreteSession as *mut core::ffi::c_void;
        let supports = self.session.supports_wake_callback();
        let fanout = match super::wake_fanout::find(key) {
            Some(f) => Some(f),
            None => super::wake_fanout::claim(key).inspect(|f| {
                f.set_live(supports);
                // SAFETY: the context is a `static` pool entry, valid for the
                // program's life; `clear_wake_signal` takes the callback off
                // before returning the entry to the pool.
                unsafe {
                    self.session
                        .set_wake_callback(Some(nros_rmw_fanout_wake_cb), f.as_ctx());
                }
            }),
        };
        match fanout {
            Some(f) => {
                if let Some(m) = f.join(ctx) {
                    self.wake_membership = Some(m);
                    // Issue 1385 — this executor now owes a teardown: leaving
                    // the fan-out (and, for the session's owner or its last
                    // member, taking the callback off the backend).
                    self.wake_cb_installed = true;
                }
            }
            None => {
                // SAFETY: `ctx` points at executor-owned wake state that
                // outlives the installation and is cleared by
                // `clear_wake_signal` on `close()`/drop.
                unsafe {
                    self.session
                        .set_wake_callback(Some(nros_rmw_runtime_wake_cb), ctx);
                }
                self.wake_cb_installed = true;
                if supports {
                    self.has_async_wake = true;
                }
            }
        }
    }

    /// phase-436 — does an arrival on any of this executor's sessions signal
    /// its wake object? Through the primary's fan-out (live until the
    /// session's owner takes the callback down), or a direct install on the
    /// primary or an extra session.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn async_wake_live(&self) -> bool {
        self.has_async_wake || self.wake_membership.is_some_and(|m| m.is_live())
    }

    /// Phase 124.B.1 — install the wake callback onto an extra
    /// session opened by `node_builder.rmw(...)`. Called from
    /// `NodeBuilder::build()` right after `extra_sessions.push(...)`.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn install_wake_signal_on_extra(&mut self, idx: usize) {
        use nros_rmw::Session as _;
        let ctx = self.wake_ctx_ptr();
        if let Some(s) = self.extra_sessions.get_mut(idx) {
            // SAFETY: same executor-owned wake state as the primary session;
            // the extra session is owned by this executor.
            unsafe {
                s.set_wake_callback(Some(nros_rmw_runtime_wake_cb), ctx);
            }
            // Issue 1385 — as on the primary.
            self.wake_cb_installed = true;
            if s.supports_wake_callback() {
                self.has_async_wake = true;
            }
        }
    }

    /// Issue 1385 — the teardown half of `install_wake_signal_on_*`, and the
    /// obligation `nros_rmw_runtime_wake_cb`'s own SAFETY comment has asserted
    /// since phase 124: *"Executor::drop must clear the callback via
    /// `set_wake_callback(None, _)` on all sessions before dropping
    /// wake_ctx"*. Nothing did. The string `set_wake_callback(None` occurred
    /// exactly once in the tree — in that comment.
    ///
    /// The context the backend holds is `Arc::as_ptr(&self.wake_ctx)`, freed
    /// with this executor. Leaving it installed is a dangling callback the
    /// backend may invoke from a worker thread or an ISR. On the Rust `open*`
    /// paths the session is `SessionStore::Owned` and dies in the same drop,
    /// so the window is narrow; on the C path it is arbitrary —
    /// `rclc_executor_fini` drops the executor and zero-fills `_opaque` while
    /// the session lives on in `rclc_support_t` until `rclc_support_fini`.
    ///
    /// Clears the primary and every extra session, then latches off, so
    /// `close()` followed by drop clears once.
    ///
    /// Only fires when THIS executor installed (see
    /// `install_wake_signal_on_primary`). Executors sharing one session were
    /// last-writer-wins on the backend's single slot until phase-436: the first
    /// to tear down cleared the other's wake. The slot now holds a wake
    /// fan-out, so a member's teardown is leaving it, and the callback comes
    /// off the backend only with the session's owner or its last member.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn clear_wake_signal(&mut self) {
        use nros_rmw::Session as _;
        if !self.wake_cb_installed {
            return;
        }
        self.wake_cb_installed = false;
        // phase-436 — a fan-out member leaves first; the callback comes off
        // the backend only when the session's OWNER leaves (the session dies
        // with it) or the last member does. A membership from an entry the
        // owner already released is a no-op, and must not touch the entry's
        // next tenant.
        let take_off_primary = match self.wake_membership.take() {
            Some(m) => {
                let fanout = m.fanout();
                let current = m.is_current();
                m.leave(nros_platform_api::yield_now);
                let owned = self.session.is_owned();
                if current && (owned || fanout.member_count() == 0) {
                    // SAFETY: as below; the entry is released only after the
                    // backend can no longer start a callback on it.
                    unsafe { self.session.set_wake_callback(None, core::ptr::null_mut()) };
                    fanout.release(nros_platform_api::yield_now);
                }
                false
            }
            None => true,
        };
        // SAFETY: clearing takes no context, and both sessions are still live
        // here — this runs BEFORE `Session::close` in `close()` and before the
        // session field is dropped in `Drop`.
        unsafe {
            if take_off_primary {
                self.session.set_wake_callback(None, core::ptr::null_mut());
            }
            for s in self.extra_sessions.iter_mut() {
                s.set_wake_callback(None, core::ptr::null_mut());
            }
        }
        self.has_async_wake = false;
    }

    /// phase-467 Row 8 — hand the PRIMARY session a graph-change target it may
    /// trigger from a worker thread, and take ownership of that target.
    ///
    /// The install half of the pair; [`clear_graph_change_signal`] is the
    /// other and the executor owes it. `guard` is CLONED, so the caller keeps
    /// its own handle to the same arena flag — that is the whole point: the
    /// pointer the backend receives is the executor's box, never the caller's
    /// storage. Issue 1385 is the same hazard on the wake slot, found after
    /// the fact; this is the shape that cannot reach it.
    ///
    /// PRIMARY only, deliberately. A graph is a property of a session, and the
    /// extra sessions of `node_builder.rmw(...)` each have their own — feeding
    /// several into one guard would make "the graph changed" unattributable
    /// while costing the caller the ability to ask which. A caller wanting a
    /// second backend's graph asks that session for its own.
    ///
    /// Returns `Err(Unsupported)` from a backend with no graph. A previously
    /// installed target is retired first, so an executor never has two.
    ///
    /// [`clear_graph_change_signal`]: Self::clear_graph_change_signal
    ///
    /// `pub(crate)`, not `pub`: the public verb is
    /// [`register_graph_change_guard_on`], which does the probe, the
    /// registration and this in the one order that cannot hand back a guard
    /// nothing fires. Exposing the install alone would let a caller reach the
    /// second step without the first.
    ///
    /// [`register_graph_change_guard_on`]: Self::register_graph_change_guard_on
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn install_graph_change_guard(
        &mut self,
        guard: &GuardCondition<'s>,
    ) -> Result<(), NodeError> {
        use nros_rmw::Session as _;
        self.clear_graph_change_signal();
        let boxed = alloc::boxed::Box::new(guard.clone());
        let ptr = (&*boxed) as *const GuardCondition as *const core::ffi::c_void;
        // SAFETY: `ptr` names heap storage this executor owns and which
        // `clear_graph_change_signal` retires from the backend before it is
        // freed. `GuardCondition` is `Send + Sync` and its `trigger()` is a
        // relaxed store plus the runtime wake hook, which is what a foreign
        // thread is allowed to do here.
        let rc = unsafe {
            self.session
                .set_graph_change_callback(Some(nros_rmw_runtime_graph_change_cb), ptr)
        };
        match rc {
            Ok(()) => {
                self.graph_change_target = Some(boxed);
                Ok(())
            }
            // `boxed` drops here, and nothing holds its pointer: the backend
            // either refused or failed, so there is no installed callback to
            // retire first.
            Err(e) => Err(NodeError::Transport(e)),
        }
    }

    /// phase-467 Row 8 — can the primary session deliver a graph-change edge?
    ///
    /// Asked by CLEARING, which is the one probe that costs nothing and cannot
    /// lie: a backend with no graph answers `Unsupported` to a `None` install
    /// just as it does to a real one, and an idempotent clear on a backend
    /// that HAS a graph is a no-op. Nullity of the vtable slot cannot answer
    /// it — `rust_adapter.rs` fills the slot for every Rust backend whether or
    /// not that backend overrides the trait method, which
    /// `check-rmw-slot-producers`'s own report says in as many words.
    ///
    /// The caller is `register_graph_change_guard_on`, which asks BEFORE it
    /// consumes an executor handle slot, so an unsupported backend costs
    /// nothing and the caller is never handed a guard nothing fires.
    /// `pub(crate)` for the same reason the install is: asking costs a CLEAR,
    /// so a caller that asks and then does nothing has silently retired a live
    /// target. The public verb asks once, on the caller's behalf.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn supports_graph_change_callback(&mut self) -> bool {
        use nros_rmw::Session as _;
        // Retire whatever is installed first — the probe IS a clear, so doing
        // it without this would silently drop a live target.
        self.clear_graph_change_signal();
        // SAFETY: a `None` install takes no context and installs nothing.
        unsafe {
            self.session
                .set_graph_change_callback(None, core::ptr::null())
                .is_ok()
        }
    }

    /// phase-467 Row 8 — the teardown half of
    /// [`install_graph_change_guard`](Self::install_graph_change_guard), and
    /// the reason that install cannot recreate issue 1385.
    ///
    /// Order is the whole content: tell the backend to stop FIRST, then drop
    /// the box it was pointing at. Reversed, the window between the free and
    /// the clear is exactly 1385's dangling callback — and on the C path that
    /// window is arbitrary, because the session outlives the executor.
    ///
    /// Latched on `graph_change_target.is_some()`, not on a separate flag: the
    /// box IS the record of having installed, so `close()` followed by drop
    /// clears once and an executor that never installed clears nothing. That
    /// is the same predicate `clear_wake_signal` needs a bool for only because
    /// its context is shared with `signal_fd()` and every guard condition.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn clear_graph_change_signal(&mut self) {
        use nros_rmw::Session as _;
        if self.graph_change_target.is_none() {
            return;
        }
        // SAFETY: clearing takes no context, and the session is still live
        // here — this runs BEFORE `Session::close` in `close()` and before the
        // session field is dropped in `Drop`.
        unsafe {
            let _ = self
                .session
                .set_graph_change_callback(None, core::ptr::null());
        }
        // Only now. The backend has been told, so nothing can be holding this
        // pointer when it is freed.
        self.graph_change_target = None;
    }

    /// Opaque context pointer the runtime wake
    /// callback receives. Encodes `(flag, mu, cv)` as a borrowed
    /// `&WakeCtx` reference; the callback decodes via
    /// `*const WakeCtx`.
    ///
    /// Lifetime: tied to the Executor instance. WakeCtx storage
    /// lives inside Executor (lazy-allocated on first install), so
    /// the pointer stays valid as long as the Executor is.
    /// POSIX signal-handler-safe wake fd.
    ///
    /// Returns a Linux `eventfd` that callers (typically POSIX
    /// signal handlers) can `write(fd, &1u64, 8)` to from any
    /// context, including signal handlers. A runtime-owned worker
    /// thread reads the fd and signals the executor's `NodeWake`, unblocking
    /// `spin_once`.
    ///
    /// The worker thread is spawned lazily on first call and
    /// joined on Executor drop. Linux-only and gated behind
    /// `feature = "signal-fd-wake"`; binaries that don't install
    /// signal handlers shouldn't enable it.
    ///
    /// Returns the raw fd. The Executor retains ownership; do not
    /// `close()` it from the caller.
    #[cfg(all(feature = "signal-fd-wake", feature = "rmw-cffi", target_os = "linux"))]
    /// Was `std::io::Result`. Same values, an error type that
    /// does not require `std`.
    pub fn signal_fd(&mut self) -> Result<core::ffi::c_int, NodeError> {
        let ctx_ptr = self.wake_ctx_ptr() as *const WakeCtx;
        if self.signal_fd.is_none() {
            self.signal_fd = Some(WakeSignalFd::new(ctx_ptr)?);
        }
        Ok(self.signal_fd.as_ref().expect("just set").fd())
    }

    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    fn wake_ctx_ptr(&mut self) -> *mut core::ffi::c_void {
        if self.wake_ctx.is_none() {
            self.wake_ctx = Some(portable_atomic_util::Arc::new(WakeCtx::new(
                self.wake_flag.clone(),
                self.node_wake.clone(),
            )));
        }
        let arc = self.wake_ctx.as_ref().expect("just set");
        portable_atomic_util::Arc::as_ptr(arc) as *mut core::ffi::c_void
    }

    /// Phase 104.C.4 — apply a Node's default SchedContext to a
    /// freshly-registered handle. Called from every `_inner`
    /// register variant after the entry slot is committed. No-op
    /// when `node_id` is None (legacy path), when the Node is
    /// out of range, or when the Node's `default_sched` is the
    /// auto-created Fifo slot (0) which matches the executor's
    /// default binding already.
    ///
    /// Phase 273 (RFC-0047) — extends with an optional `group` name.
    /// Precedence: **group table > node default > no binding** (SC 0).
    /// When `group` is `Some(g)`, consults `group_sched_table` first;
    /// if no entry exists for `(name, namespace, g)` falls back to the
    /// node's `default_sched`. When `group` is `None` the entity is in the
    /// node's default group and the group table is not consulted.
    ///
    /// The rank follows the same precedence: the group's seeded rank
    /// (`bind_group_rank`), else the node's (`bind_node_rank`).
    ///
    /// The slot also records its group (`SlotTag::group_node` / `group`),
    /// interning a named group in the group table, and then joins the group's
    /// level (below).
    ///
    /// Handles can still override per-call via
    /// `bind_handle_to_sched_context(handle, sc_id)` post-register, within
    /// the group rule.
    pub(crate) fn apply_node_default_sched(
        &mut self,
        slot: usize,
        node_id: Option<super::node_record::NodeId>,
        group: Option<&str>,
    ) {
        let Some(id) = node_id else { return };
        // Copy name, namespace, and default_sched out so the borrow on
        // `self.nodes` is released before the group-table borrows and the
        // mutable `sched_context_bindings` write below.
        let (name, namespace, node_sc, node_rank) = {
            let Some(rec) = self.nodes.get(id.index()) else {
                return;
            };
            (
                rec.name.clone(),
                rec.namespace.clone(),
                rec.default_sched,
                rec.rank,
            )
        };
        if slot >= self.entries.len() {
            return;
        }
        // The slot's group. A named group is interned in the group table; if
        // the table cannot take it (full, or a name past its 32 bytes) the
        // entity is counted in its node's DEFAULT group instead. That can
        // only over-constrain (two groups treated as one), never let a group
        // split, and such a group is unseeded by construction (a seeded one is
        // already in the table), so its seed is the node's, as the default
        // group's is.
        let gid = match group {
            Some(g) => self
                .group_entry(name.as_str(), namespace.as_str(), g)
                .map_or(
                    super::types::SlotTag::DEFAULT_GROUP,
                    Self::group_id_of_entry,
                ),
            None => super::types::SlotTag::DEFAULT_GROUP,
        };
        // Phase 273: group table > node default, for both halves.
        let (group_sc, group_rank) = if gid == super::types::SlotTag::DEFAULT_GROUP {
            (None, None)
        } else {
            let e = &self.group_sched_table[gid as usize - 1];
            (e.3, e.4)
        };
        let sc = group_sc.unwrap_or(node_sc);
        let rank = group_rank.unwrap_or(node_rank);
        let group_node =
            u8::try_from(id.index() + 1).unwrap_or(super::types::SlotTag::NO_GROUP_NODE);
        if let Some(tag) = self.slot_tags.get_mut(slot) {
            // phase-509 P2 -- the entry dispatches at its group's rank (its
            // node's, unless the group seeded one), whatever sched context it
            // ends up bound to.
            tag.rank = rank;
            tag.group_node = group_node;
            tag.group = gid;
        }
        let sc_idx = sc.0 as usize;
        if sc.0 != 0 && sc_idx < self.sched_contexts.len() && self.sched_contexts[sc_idx].is_some()
        {
            self.sched_context_bindings[slot] = sc;
        }
        self.join_group_level(slot);
    }

    // RFC-0150 S2.R12 -- how a group's level is decided when its members
    // register at different times. Every registered member of a group holds
    // one rank and one level (see `group_split_guard`). A member registering
    // into a group that already has members takes the MORE URGENT of its own
    // seed and the group's, and the group follows it:
    //
    // * rank: the group's rank becomes min(newcomer's rank, group's rank),
    //   applied to every member -- "the most urgent rank among them";
    // * level: with the rank unified, if the newcomer's sched context puts it
    //   on a more urgent level than the group's, every member is rebound to
    //   the newcomer's context; otherwise the newcomer adopts a member's.
    //
    // So no order of registration fixes the group at its first member's
    // level, and none splits it. A registration moving its whole group is the
    // allowed kind of move (all members together); a bind that names ONE
    // member is refused instead (`group_split_guard`), because a caller who
    // named one callback did not ask for its siblings to move. In practice
    // seeds are group-wide, so members register with equal seeds and this
    // only acts after a runtime bind moved a lone first member.
    fn join_group_level(&mut self, slot: usize) {
        let (group_node, group) = match self.slot_tags.get(slot) {
            Some(t) if t.group_node != super::types::SlotTag::NO_GROUP_NODE => {
                (t.group_node, t.group)
            }
            _ => return,
        };
        let Some(sibling) =
            (0..self.entries.len()).find(|&j| j != slot && self.same_group(j, group_node, group))
        else {
            return;
        };
        let mine = self.slot_tags[slot].rank;
        let theirs = self.slot_tags[sibling].rank;
        let rank = mine.min(theirs);
        self.slot_tags[slot].rank = rank;
        if rank < theirs {
            for j in 0..self.entries.len() {
                if self.same_group(j, group_node, group) {
                    self.slot_tags[j].rank = rank;
                }
            }
        }
        let my_level = self.slot_level(slot);
        let group_level = self.slot_level(sibling);
        if my_level < group_level {
            let sc = self.sched_context_bindings[slot];
            for j in 0..self.entries.len() {
                if self.same_group(j, group_node, group) {
                    self.sched_context_bindings[j] = sc;
                }
            }
        } else if my_level > group_level {
            self.sched_context_bindings[slot] = self.sched_context_bindings[sibling];
        }
    }

    /// Scoped Node-handle access. The closure
    /// receives a [`NodeHandle`](crate::executor::NodeHandle) bound to the
    /// requested [`NodeId`](crate::executor::NodeId)'s
    /// session + identity. Use the standard `Node::create_publisher`,
    /// `create_subscription`, etc. APIs inside.
    ///
    /// rclcpp-aligned bridge pattern:
    ///
    /// ```ignore
    /// let node_in = exec.node_builder("ingress").rmw("zenoh").build()?;
    /// let node_out = exec.node_builder("egress").rmw("xrce").build()?;
    ///
    /// let pub_out = exec.with_node(node_out, |n| {
    ///     n.create_publisher::<Int32>("/fwd")
    /// })??;
    ///
    /// exec.with_node(node_in, |n| {
    ///     n.create_subscription_buffered::<Int32, _, 1024>(
    ///         "/src", qos(), move |m| { let _ = pub_out.publish(m); }
    ///     )
    /// })??;
    /// ```
    ///
    /// The closure can return any type; double-`?` unwraps the
    /// outer `Result<R, NodeError>` from `with_node` and the inner
    /// result returned by the closure.
    /// Flat-Result variant of
    /// [`with_node`](Self::with_node). When the closure already
    /// returns `Result<R, NodeError>`, this avoids the double-`?`:
    ///
    /// ```ignore
    /// // Without `with_node_try`:
    /// let pub_ = exec.with_node(id, |n| n.create_publisher(...))??;
    ///
    /// // With `with_node_try`:
    /// let pub_ = exec.with_node_try(id, |n| n.create_publisher(...))?;
    /// ```
    pub fn with_node_try<R>(
        &mut self,
        id: super::node_record::NodeId,
        f: impl FnOnce(&mut NodeHandle<'_>) -> Result<R, NodeError>,
    ) -> Result<R, NodeError> {
        self.with_node(id, f)?
    }

    pub fn with_node<R>(
        &mut self,
        id: super::node_record::NodeId,
        f: impl FnOnce(&mut NodeHandle<'_>) -> R,
    ) -> Result<R, NodeError> {
        let (name, ns, session_idx, gate) = {
            let r = self
                .nodes
                .get(id.index())
                .ok_or(NodeError::InvalidSchedContextBinding)?;
            (
                r.name.clone(),
                r.namespace.clone(),
                r.session_idx,
                core::ptr::NonNull::from(&r.publish_gate),
            )
        };
        let monitors = self.monitor_table;
        let age_monitors = self.age_table;
        let epoch = self.epoch_us_fn;
        let domain_id = self.domain_id;
        let (session, remaps) = self
            .session_and_remaps_at_mut(session_idx)
            .ok_or(NodeError::BackendMismatch)?;
        // SAFETY: short-lived scoped reference. `Node::new` takes
        // `&mut ConcreteSession`; lifetime is bound to this fn's
        // body via the closure's borrow of `node`.
        // issue 0801 (second half) — the executor's domain, NOT a literal 0.
        // 429d5a581 fixed the ELEVEN arena `TopicInfo`s and left the THREE
        // `NodeHandle::new` sites, so an entity created through a node HANDLE
        // (`with_node`, `node`, ~~`node_on`~~) still declared on domain 0 while the
        // arena path declared on the configured one. Same split the issue is
        // about, one constructor over: `loan_e2e` publishes through a handle and
        // subscribes through the arena, so it delivered on domain 0 and on
        // nothing else.
        let mut node = NodeHandle::new(name, ns, session, remaps, domain_id);
        node.set_publish_gate(gate);
        // RFC-0052 W3b.4/.5 — seed the baked monitor tables so contracted
        // publishers/subscribers attach their cells without entry glue.
        node.set_monitors(monitors);
        node.set_age_monitors(age_monitors, epoch);
        Ok(f(&mut node))
    }

    /// Find a registered executor node by final name and namespace.
    pub fn node_id_by_name(
        &self,
        name: &str,
        namespace: &str,
    ) -> Option<super::node_record::NodeId> {
        self.nodes
            .iter()
            .enumerate()
            .find(|(_, node)| {
                node.name.as_str() == name
                    && nros_rmw::same_namespace(node.namespace.as_str(), namespace)
            })
            .map(|(index, _)| super::node_record::NodeId::from_raw(index as u8))
    }

    /// Create a node on this executor.
    ///
    /// Registers the node in the executor's table, deduplicating on
    /// `(name, namespace)`.
    ///
    /// # This is `rclrs::Executor::create_node`
    ///
    /// Same name, same
    /// place in the sequence — `Context` → executor → node — so a ported rclrs
    /// `main` lands here unchanged:
    ///
    /// ```ignore
    /// let context = nros::Context::default_from_env()?;
    /// let mut executor = context.create_executor()?;
    /// let mut node = executor.create_node("talker")?;
    /// ```
    ///
    /// Two differences from upstream, both structural and both named in the
    /// ledger row (`rust:Executor::create_node`): ours takes `&mut self`,
    /// because the node is registered in the executor's compile-time-sized
    /// table rather than allocated, and it hands back a borrowing
    /// [`NodeHandle`] rather than an `Arc<Node>`, because there is no
    /// allocator. Neither is silent — the compiler names both.
    ///
    /// The name comes from HERE, not from
    /// [`ExecutorConfig::node_name`](crate::ExecutorConfig::node_name), whose
    /// builder spelling is deprecated for exactly this reason: one executor
    /// holds several named nodes, so a name on the session config
    /// can only ever describe the first of them.
    ///
    /// Until 2026-08-24 this path registered NOTHING. It built a `NodeHandle`
    /// and returned it, so `node_id_by_name` could not find a node the caller
    /// had just created, and two calls with one name handed out two handles the
    /// executor had never heard of. `create_node_on_with_domain` had the dedup
    /// (added there when N bridge endpoints overflowed the table);
    /// the plain path never got it.
    ///
    /// That is a prerequisite for the `create_node` vtable slot, whose contract
    /// is that the runtime calls it ONCE per distinct `(name, namespace)`:
    /// without a registry to check, the runtime would call it once per
    /// `create_node` and every backend would need its own dedup — which is the
    /// registry the slot exists to delete (zenoh's `ensure_node_liveliness`
    /// linear-scans `per_node_liveliness` for exactly this reason).
    ///
    /// The table is bounded by `MAX_NODES` (`NROS_EXECUTOR_MAX_NODES`, default
    /// 4), so a caller creating a fifth DISTINCT node now gets
    /// `NodeError::NodeTableFull` where it previously got a handle. That is the
    /// bound doing its job: a node the executor does not know about cannot
    /// carry a sched context, a QoS override, or a graph identity. Repeated
    /// calls with the SAME name are free.
    ///
    /// Takes rclrs's `impl IntoNodeOptions`: a bare name
    /// (`create_node("talker")`) or a [`NodeOptions`](crate::NodeOptions)
    /// (`create_node("talker".namespace("/robot"))`). Here the options'
    /// DEFAULTS mean "the executor's": namespace `/` places the node in the
    /// executor's own namespace and domain `0` on its own session, as a bare
    /// name always did. A non-default value is applied, so an explicit `/`
    /// under an executor configured with another namespace, or an explicit
    /// domain 0 under another domain, is not expressible here; open a node on
    /// another domain with [`create_node_on_with_domain`](Self::create_node_on_with_domain).
    pub fn create_node<'o>(
        &mut self,
        options: impl crate::IntoNodeOptions<'o>,
    ) -> Result<super::node::Node<'_, 's>, NodeError> {
        let options = options.into_node_options();
        let name = options.name;
        if name.len() > 64 {
            return Err(NodeError::NameTooLong);
        }
        let namespace = (options.namespace != "/").then_some(options.namespace);
        // Dedup against the namespace the node lands in -- the executor's
        // own when none is named, which is what `node_builder` gives it.
        // phase-483 W2: this returns THE node type (`Node`, re-exported as
        // `nros::Node`), the same handle `node_mut` gives a component, where
        // it used to return a session-borrowing `NodeHandle` with a different
        // method set.
        let lookup_ns = match namespace {
            Some(ns) => heapless::String::<64>::try_from(ns).map_err(|_| NodeError::NameTooLong)?,
            None => self.namespace.clone(),
        };
        let id = match self.node_id_by_name(name, lookup_ns.as_str()) {
            Some(id) => id,
            None => {
                let mut builder = self.node_builder(name);
                if let Some(ns) = namespace {
                    builder = builder.namespace(ns);
                }
                if options.domain_id != 0 {
                    builder = builder.domain_id(options.domain_id);
                }
                builder.build()?
            }
        };
        Ok(super::node::Node::new(self, id))
    }

    /// Bridge-mode node factory. Registers a Node
    /// bound to the named RMW backend by opening (or reusing) an
    /// extra session via `node_builder().rmw(rmw).build()`, then
    /// returns a [`NodeHandle`](crate::executor::NodeHandle) borrowing that
    /// session. Use when the
    /// binary intentionally links more than one backend and a Node
    /// must speak a specific one.
    ///
    /// The single-backend common case should keep using
    /// [`create_node`](Self::create_node) — this entry costs an
    /// extra session lookup and serves no purpose when only one
    /// backend is registered.
    #[cfg(feature = "rmw-cffi")]
    pub fn create_node_on(
        &mut self,
        name: &str,
        rmw: &str,
    ) -> Result<super::node::Node<'_, 's>, NodeError> {
        self.create_node_on_with_domain(name, rmw, None, None)
    }

    /// Like [`create_node_on`](Self::create_node_on) but pins the extra
    /// session's domain id. Required for a multi-domain config-driven bridge:
    /// an extra RMW session's participant domain follows the **node builder's**
    /// `domain_id` (`resolve_session_slot` → `domain_id.unwrap_or(0)`), NOT the
    /// `SessionSpec`'s — so without this an egress on a non-zero domain silently
    /// opens on domain 0 and never matches its receiver.
    /// `None` domain preserves the legacy domain-0 default. `locator` pins the
    /// extra session's address — REQUIRED for an agent-based backend (xrce: the
    /// Micro-XRCE-DDS Agent addr) whose session can't be opened locator-less;
    /// `None` keeps the rmw-default (cyclonedds is domain-discovered, no locator).
    pub fn create_node_on_with_domain(
        &mut self,
        name: &str,
        rmw: &str,
        domain_id: Option<u32>,
        locator: Option<&str>,
    ) -> Result<super::node::Node<'_, 's>, NodeError> {
        if name.len() > 64 {
            return Err(NodeError::NameTooLong);
        }
        // Reuse an existing Node of this name rather than growing the node table
        // (phase-267 non-flat): a config-driven bridge calls this once per bridge
        // ENDPOINT, and the same session node (`s0`/`s1`) recurs across every
        // `[[bridge]]`. Without dedup, N bridges push 2N records and overflow
        // `MAX_NODES`. Names are unique per session in a generated bridge config,
        // so matching by name is unambiguous.
        let id = if let Some(i) = self.nodes.iter().position(|n| n.name.as_str() == name) {
            super::node_record::NodeId::from_raw(i as u8)
        } else {
            let mut builder = self.node_builder(name).rmw(rmw);
            if let Some(d) = domain_id {
                builder = builder.domain_id(d);
            }
            if let Some(loc) = locator {
                builder = builder.locator(loc);
            }
            builder.build()?
        };
        Ok(super::node::Node::new(self, id))
    }

    /// Drive transport I/O (poll network, dispatch callbacks).
    #[allow(dead_code)]
    pub(crate) fn drive_io(&mut self, timeout_ms: i32) -> Result<(), NodeError> {
        self.session
            .drive_io(timeout_ms)
            .map_err(|_| NodeError::Transport(TransportError::PollFailed))
    }

    /// Close the underlying session, running the shutdown hooks around it.
    ///
    /// The order is the feature:
    ///
    /// 1. every registered PRE-shutdown hook, while the session is still open
    ///    and every entity still works — this is where a node publishes a final
    ///    state, answers a last request, parks an actuator or releases a bus;
    /// 2. the session close;
    /// 3. every registered ON-shutdown hook.
    ///
    /// A hook runs EXACTLY ONCE: each phase table is emptied before its first
    /// hook is invoked, so a second `close()` — or the [`Drop`] sweep after one
    /// — finds nothing left to run. Step 2 runs even
    /// if a pre-shutdown hook was registered and step 3 even if the close
    /// failed — a hook cannot strand the session, and a dead session must not
    /// strand the hooks.
    ///
    /// # This is a CLEAN-STOP facility and nothing more
    ///
    /// A watchdog reset, a hard fault or a panic does not come through here, so
    /// these hooks do not run then. Nothing in a fixed static table can promise
    /// otherwise, and an API that implied it would be worse than none: hardware
    /// that must be safe across an abnormal stop needs a hardware answer (a
    /// pull-down, a watchdog-driven output disable), not a callback.
    pub fn close(&mut self) -> Result<(), NodeError> {
        self.run_shutdown_hooks(super::types::ShutdownPhase::Pre);
        // Issue 1385 — hand the callback back BEFORE closing the session that
        // holds it. `close()` leaves the executor alive, so without this a
        // later `set_wake_callback` from the drop sweep would reach a session
        // the backend has already torn down.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        self.clear_wake_signal();
        // phase-467 Row 8 — the same obligation on the graph-change slot, and
        // it has to be discharged in the same place for the same reason.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        self.clear_graph_change_signal();
        // phase-556 W13 -- the runtime's `/rosout` writers go before the
        // session that holds them.
        #[cfg(feature = "rosout")]
        self.release_rosout();
        let result = self
            .session
            .close()
            .map_err(|_| NodeError::Transport(TransportError::ConnectionFailed));
        self.run_shutdown_hooks(super::types::ShutdownPhase::Post);
        result
    }

    /// Register a hook to run BEFORE the session is closed (issue 0790).
    ///
    /// rclcpp's `Context::add_pre_shutdown_callback`. Returns the handle
    /// [`Self::remove_pre_shutdown_callback`] takes, or
    /// [`NodeError::ShutdownCallbacksFull`] when the phase table is full —
    /// raise `NROS_EXECUTOR_MAX_SHUTDOWN_CBS` (default 2) at build time.
    ///
    /// # Safety
    /// `callback` must be safe to invoke exactly once with `context`, and
    /// `context` must stay valid until the hook runs or is removed. The hook
    /// runs on whichever task calls [`Self::close`] (or drops the executor),
    /// which is not necessarily the task that registered it.
    pub(crate) unsafe fn add_pre_shutdown_callback(
        &mut self,
        callback: super::types::ShutdownCallbackFn,
        context: *mut core::ffi::c_void,
    ) -> Result<super::types::ShutdownCallbackHandle, NodeError> {
        Self::claim_shutdown_slot(
            &mut self.pre_shutdown_hooks,
            super::types::ShutdownPhase::Pre,
            callback,
            context,
        )
    }

    /// Register a hook to run AFTER the session is closed (issue 0790).
    ///
    /// rclcpp's `Context::add_on_shutdown_callback` / `rclcpp::on_shutdown`.
    /// Entities are gone by the time it runs, so anything that needs the wire
    /// belongs in [`Self::add_pre_shutdown_callback`] instead.
    ///
    /// # Safety
    /// Same contract as [`Self::add_pre_shutdown_callback`].
    pub(crate) unsafe fn add_on_shutdown_callback(
        &mut self,
        callback: super::types::ShutdownCallbackFn,
        context: *mut core::ffi::c_void,
    ) -> Result<super::types::ShutdownCallbackHandle, NodeError> {
        Self::claim_shutdown_slot(
            &mut self.on_shutdown_hooks,
            super::types::ShutdownPhase::Post,
            callback,
            context,
        )
    }

    /// Remove a pre-shutdown hook. `true` if `handle` named a live one.
    ///
    /// rclcpp's `Context::remove_pre_shutdown_callback`, and `bool` for the
    /// same reason: "it was not there" is an ordinary answer (the hook may
    /// already have run), not an error. A handle issued for the OTHER phase
    /// returns `false` and removes nothing — that is what the phase tag in
    /// [`ShutdownCallbackHandle`] buys.
    ///
    /// [`ShutdownCallbackHandle`]: super::types::ShutdownCallbackHandle
    pub(crate) fn remove_pre_shutdown_callback(
        &mut self,
        handle: super::types::ShutdownCallbackHandle,
    ) -> bool {
        Self::release_shutdown_slot(
            &mut self.pre_shutdown_hooks,
            super::types::ShutdownPhase::Pre,
            handle,
        )
    }

    /// Remove an on-shutdown hook. See [`Self::remove_pre_shutdown_callback`].
    pub(crate) fn remove_on_shutdown_callback(
        &mut self,
        handle: super::types::ShutdownCallbackHandle,
    ) -> bool {
        Self::release_shutdown_slot(
            &mut self.on_shutdown_hooks,
            super::types::ShutdownPhase::Post,
            handle,
        )
    }

    /// How many hooks are currently registered for `phase`. Diagnostic /
    /// test surface, and what a "did my registration land?" assertion reads.
    pub fn shutdown_callback_count(&self, phase: super::types::ShutdownPhase) -> usize {
        let table = match phase {
            super::types::ShutdownPhase::Pre => &self.pre_shutdown_hooks,
            super::types::ShutdownPhase::Post => &self.on_shutdown_hooks,
        };
        table.iter().flatten().count()
    }

    /// Claim the first free slot of a phase table.
    fn claim_shutdown_slot(
        table: &mut [Option<super::types::ShutdownHook>],
        phase: super::types::ShutdownPhase,
        callback: super::types::ShutdownCallbackFn,
        context: *mut core::ffi::c_void,
    ) -> Result<super::types::ShutdownCallbackHandle, NodeError> {
        for (index, slot) in table.iter_mut().enumerate() {
            if slot.is_some() {
                continue;
            }
            let handle = super::types::ShutdownCallbackHandle::new(phase, index)
                .ok_or(NodeError::ShutdownCallbacksFull)?;
            *slot = Some(super::types::ShutdownHook { callback, context });
            return Ok(handle);
        }
        Err(NodeError::ShutdownCallbacksFull)
    }

    /// Clear a slot of a phase table, rejecting a handle from the other phase.
    fn release_shutdown_slot(
        table: &mut [Option<super::types::ShutdownHook>],
        phase: super::types::ShutdownPhase,
        handle: super::types::ShutdownCallbackHandle,
    ) -> bool {
        if handle.phase() != Some(phase) {
            return false;
        }
        match table.get_mut(handle.index()) {
            Some(slot) => slot.take().is_some(),
            None => false,
        }
    }

    /// Run — and consume — every hook registered for `phase`, in registration
    /// order.
    ///
    /// The table is EMPTIED BEFORE the first callback runs, not slot by slot as
    /// the loop walks it, and both halves of that matter:
    ///
    /// * "exactly once" becomes a property of the table rather than of the
    ///   caller — a second `close()`, or the `Drop` sweep after one, finds
    ///   nothing left to run;
    /// * the `&mut self` borrow ENDS before any foreign code is invoked. A hook
    ///   is an `extern "C" fn` that may hold a raw pointer back to this
    ///   executor (the C and C++ shims hand out exactly that), so a hook that
    ///   registers or removes another one must not be running inside a live
    ///   `&mut` into the table it is touching.
    pub(crate) fn run_shutdown_hooks(&mut self, phase: super::types::ShutdownPhase) {
        let table = match phase {
            super::types::ShutdownPhase::Pre => &mut self.pre_shutdown_hooks,
            super::types::ShutdownPhase::Post => &mut self.on_shutdown_hooks,
        };
        // `ShutdownHook` is `Copy` (a fn pointer and a raw pointer), so this is
        // a register-width move of a table whose default size is two slots —
        // not a reason to keep the borrow open across the calls.
        let hooks = *table;
        *table = [None; crate::config::MAX_SHUTDOWN_CBS];
        for hook in hooks.iter().flatten() {
            // SAFETY: the `add_*_shutdown_callback` caller promised `callback`
            // is safe to invoke once with `context`, and that `context` stays
            // valid until the hook runs or is removed. This is that one call,
            // and the table is already cleared so it cannot happen again.
            unsafe {
                (hook.callback)(hook.context);
            }
        }
    }

    /// Enroll a component into the executor-owned
    /// tick registry. Called by `nros`'s `install`/`register_node_borrowed`
    /// after it builds the `Arc<ComponentCell>`: `state` is the leaked
    /// `Arc<ComponentCell>` (the slot takes ownership), `tick`/`drop` are the
    /// `nros`-side trampolines (see `ComponentSlot`). The slot's `tick`
    /// runs at the tail of every [`spin_once`](Self::spin_once); its `drop`
    /// runs once on `Executor::drop`. On an executor whose
    /// levels own their slots, the component belongs to the registering
    /// level, and only that level's pass ticks it.
    ///
    /// Returns `Err(())` when the registry is full (`MAX_NODES` — raise via
    /// `NROS_EXECUTOR_MAX_NODES` at build time). On error the caller still
    /// owns `state` (the slot was not stored) and must drop it.
    ///
    /// # Safety
    /// `state` must be a `*mut` produced by leaking the component cell the
    /// `tick`/`drop` trampolines expect (an `Arc<ComponentCell>` via
    /// `Arc::into_raw` in the canonical `nros` caller), and must remain valid
    /// until the matching `drop` runs. `tick` must be safe to invoke with
    /// `(state, exec_ctx = *mut Executor)` each spin; `drop` must be safe to
    /// invoke exactly once with `state`.
    #[doc(hidden)]
    #[allow(clippy::result_unit_err)]
    pub unsafe fn enroll_component(
        &mut self,
        state: *mut core::ffi::c_void,
        tick: unsafe extern "C" fn(*mut core::ffi::c_void, *mut core::ffi::c_void),
        drop: unsafe extern "C" fn(*mut core::ffi::c_void),
    ) -> Result<(), ()> {
        unsafe { self.enroll_component_ticking(state, tick, drop, true) }
    }

    /// [`enroll_component`](Self::enroll_component), stating
    /// whether the component's `tick` does any work. `ticks == false` lets
    /// the entry park past the spin cadence (see
    /// [`entry_spin_budget`](Self::entry_spin_budget)).
    ///
    /// # Safety
    /// As [`enroll_component`](Self::enroll_component).
    #[doc(hidden)]
    #[allow(clippy::result_unit_err)]
    pub unsafe fn enroll_component_ticking(
        &mut self,
        state: *mut core::ffi::c_void,
        tick: unsafe extern "C" fn(*mut core::ffi::c_void, *mut core::ffi::c_void),
        drop: unsafe extern "C" fn(*mut core::ffi::c_void),
        ticks: bool,
    ) -> Result<(), ()> {
        let level = self.worker.registering_level;
        self.component_slots
            .push(ComponentSlot {
                state,
                tick,
                drop,
                level,
                ticks,
            })
            .map_err(|_| ())
    }

    /// Whether an enrolled component polls from its `tick`.
    pub fn has_ticking_component(&self) -> bool {
        self.component_slots.iter().any(|s| s.ticks)
    }

    /// Current enrolled component-slot count.
    /// Diagnostic / test surface.
    #[doc(hidden)]
    pub fn component_slot_count(&self) -> usize {
        self.component_slots.len()
    }

    /// The enrolled components' opaque `state` pointers, in enroll
    /// order. Each is the *leaked* `Arc<ComponentCell>` `enroll_component` was
    /// handed (see `ComponentSlot::state`); the `nros` layer re-borrows them
    /// to fold per-component dispatch counters into
    /// `observed_callback_counts` — install-seam components
    /// (`register_node_borrowed`) live ONLY here, not in
    /// `ExecutorNodeRuntime::components`, so the hosted-spin counts read zero
    /// without this surface.
    #[doc(hidden)]
    pub fn enrolled_component_states(&self) -> impl Iterator<Item = *mut core::ffi::c_void> + '_ {
        self.component_slots.iter().map(|slot| slot.state)
    }

    /// Get a reference to the underlying session.
    pub fn session(&self) -> &session::ConcreteSession {
        &self.session
    }

    /// Get a mutable reference to the underlying session.
    pub fn session_mut(&mut self) -> &mut session::ConcreteSession {
        &mut self.session
    }

    /// Session-level connectivity probe. Wire-level
    /// round-trip "is the peer / agent / router still reachable?"
    /// — cheaper than the service-availability probe (no discovery
    /// state required).
    ///
    /// Returns `Ok(())` on reply within `timeout_ms`,
    /// `Err(NodeError::Transport(Timeout))` on no reply,
    /// `Err(NodeError::Transport(SessionLost))` when the peer replied and no
    /// longer holds this session (an XRCE Agent that restarted),
    /// `Err(NodeError::Transport(Unsupported))` when the active
    /// backend can't probe.
    ///
    /// Mirrors micro-ROS's `rmw_uros_ping_agent`. A timeout is not a verdict:
    /// the peer may be down and come back to the same session. `SessionLost`
    /// is, and stays: drop the executor and open a new one. On XRCE,
    /// [`spin_once`](Self::spin_once) reports the same error by itself once a
    /// quiet link's probe has heard it, so a loop that spins
    /// needs no ping of its own.
    pub fn ping(&mut self, timeout_ms: i32) -> Result<(), NodeError> {
        use nros_rmw::Session;
        self.session
            .ping_session(timeout_ms)
            .map_err(NodeError::Transport)
    }

    /// Every node on the graph, with its namespace.
    ///
    /// `visit(name, namespace, enclave)` is called once per node and returns
    /// `false` to stop early. A VISITOR rather than a returned collection
    /// because there is no allocator at this layer and the graph has no bound
    /// the caller can know; peak extra memory is one entry. Every string is
    /// BORROWED for the duration of the call.
    ///
    /// `enclave` is `None` where the backend does not track one, which is what
    /// lets one call answer both `rmw_get_node_names` and
    /// `rmw_get_node_names_with_enclaves`.
    ///
    /// **This reports what has already been DISCOVERED, and never blocks.** The
    /// first call after startup legitimately sees a partial graph — the backend
    /// keeps a standing query fed by `spin`, so the view fills in over
    /// successive calls. Code that waits for a peer should poll, not call once
    /// and conclude. An empty result is "nobody seen yet", never "nobody
    /// exists".
    ///
    /// `Err(Transport(Unsupported))` from a backend with no graph — distinct
    /// from an empty graph, deliberately.
    pub fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::Session;
        self.session
            .get_node_names(visit)
            .map_err(NodeError::Transport)
    }

    /// Every topic on the graph, with the types on it.
    ///
    /// `visit(topic_name, types)` is called once per distinct TOPIC — a topic
    /// carrying two types is one call with two entries, not two calls. `types`
    /// may legitimately be empty on a partially discovered graph: reporting the
    /// name without a type beats dropping it.
    ///
    /// Same discovery caveat as [`Self::get_node_names`].
    pub fn get_topic_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::Session;
        self.session
            .get_topic_names_and_types(visit)
            .map_err(NodeError::Transport)
    }

    /// Every service on the graph, with its types.
    /// As [`Self::get_topic_names_and_types`], over servers and clients.
    pub fn get_service_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::Session;
        self.session
            .get_service_names_and_types(visit)
            .map_err(NodeError::Transport)
    }

    /// How many publishers are visible on `topic_name`.
    ///
    /// `topic_name` is a ROS name (`"/chatter"`). A count reflects what has
    /// been DISCOVERED, so it can be low right after startup and is never a
    /// proof of absence — see [`Self::get_node_names`].
    pub fn count_publishers(&mut self, topic_name: &str) -> Result<usize, NodeError> {
        use nros_rmw::Session;
        self.session
            .count_publishers(topic_name)
            .map_err(NodeError::Transport)
    }

    /// How many subscribers are visible on `topic_name`.
    /// See [`Self::count_publishers`] for the caveats.
    pub fn count_subscribers(&mut self, topic_name: &str) -> Result<usize, NodeError> {
        use nros_rmw::Session;
        self.session
            .count_subscribers(topic_name)
            .map_err(NodeError::Transport)
    }

    /// How many service CLIENTS are visible on `service_name`,
    /// upstream (Jazzy) `rcl_count_clients`. `service_name` is a ROS name
    /// (`"/add_two_ints"`); same discovery caveats as
    /// [`Self::count_publishers`], and a backend with no graph answers
    /// `Unsupported`, never `0`.
    pub fn count_clients(&mut self, service_name: &str) -> Result<usize, NodeError> {
        use nros_rmw::Session;
        self.session
            .count_clients(service_name)
            .map_err(NodeError::Transport)
    }

    /// How many service SERVERS are visible on `service_name`,
    /// upstream (Jazzy) `rcl_count_services`. See [`Self::count_clients`].
    pub fn count_services(&mut self, service_name: &str) -> Result<usize, NodeError> {
        use nros_rmw::Session;
        self.session
            .count_services(service_name)
            .map_err(NodeError::Transport)
    }

    /// What one named node PUBLISHES, with the types.
    ///
    /// `visit(topic_name, types)` per distinct topic. A node the graph has not
    /// discovered yields no visits, which is not an error — see
    /// [`Self::get_node_names`] for why an empty answer means "not seen yet".
    pub fn get_publisher_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::{GraphEntityKind, Session};
        self.session
            .get_names_and_types_by_node(
                GraphEntityKind::Publisher,
                node_name,
                node_namespace,
                visit,
            )
            .map_err(NodeError::Transport)
    }

    /// What one named node SUBSCRIBES to, with the types.
    ///
    /// **`subscription`, not `subscriber`** — this is rclrs's spelling
    /// (`get_subscription_names_and_types_by_node`), and the Rust surface takes
    /// its vocabulary from rclrs so a user porting Rust ROS 2 code types what
    /// they already know. The C surface says `subscriber` because rcl does, and
    /// the vtable slot says `subscriber` because upstream rmw does. Three
    /// layers, three upstreams, one word each — not drift. A separate sweep owns the
    /// wider verb sweep.
    pub fn get_subscription_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::{GraphEntityKind, Session};
        self.session
            .get_names_and_types_by_node(
                GraphEntityKind::Subscriber,
                node_name,
                node_namespace,
                visit,
            )
            .map_err(NodeError::Transport)
    }

    /// What services one named node SERVES, with the types.
    pub fn get_service_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::{GraphEntityKind, Session};
        self.session
            .get_names_and_types_by_node(GraphEntityKind::Service, node_name, node_namespace, visit)
            .map_err(NodeError::Transport)
    }

    /// What services one named node CALLS, with the types.
    pub fn get_client_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::{GraphEntityKind, Session};
        self.session
            .get_names_and_types_by_node(GraphEntityKind::Client, node_name, node_namespace, visit)
            .map_err(NodeError::Transport)
    }

    /// The publishers on `topic_name`, one visit each.
    ///
    /// Each `GraphEndpointInfo` BORROWS its strings for the duration of the
    /// visit; copy anything kept.
    ///
    /// It carries no QoS. The granted profile is what would answer "why is
    /// nothing arriving", and no backend can read one back yet — reporting the
    /// remote's DECLARED profile instead would be a confident wrong answer, so
    /// the field is absent rather than misleading.
    pub fn get_publishers_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::Session;
        self.session
            .get_endpoint_info_by_topic(true, topic_name, visit)
            .map_err(NodeError::Transport)
    }

    /// The subscriptions on `topic_name`, one visit each.
    /// See [`Self::get_publishers_info_by_topic`].
    pub fn get_subscriptions_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), NodeError> {
        use nros_rmw::Session;
        self.session
            .get_endpoint_info_by_topic(false, topic_name, visit)
            .map_err(NodeError::Transport)
    }

    /// Block until at least `count` publishers are visible on
    /// `topic_name`, or `timeout` elapses. Upstream's `rcl_wait_for_publishers`.
    ///
    /// Returns `Ok(true)` when the graph showed at least `count` inside the
    /// budget, `Ok(false)` on timeout. The startup-ordering primitive one
    /// entity kind over from [`EmbeddedServiceClient::wait_for_service`](super::handles::EmbeddedServiceClient::wait_for_service),
    /// and built the same way: a spin on a discovery read, so other
    /// subscriptions and timers keep making progress while it waits.
    ///
    /// **This is the one blocking member of the graph family, and it does not
    /// weaken the family's contract — it composes it.** The query underneath
    /// ([`count_publishers`](Self::count_publishers)) still reports only what
    /// has been DISCOVERED and still never blocks; what waits is this loop,
    /// and it waits by POLLING that query. The blocking-API rules govern
    /// it, and that rule does not forbid blocking: it requires a blocking
    /// helper to take an executor and drive it, which is what makes the
    /// timeout reliable on a single-threaded transport and what makes the
    /// reentrancy visible at the call site.
    ///
    /// **`Unsupported` is propagated IMMEDIATELY, not waited out** — and this
    /// is the one place it deliberately differs from `wait_for_service`, which
    /// treats a backend that cannot answer as "keep waiting" and reports
    /// `Ok(false)` at the deadline. That is right for a service
    /// probe, where not-yet-answerable is a transient. It is wrong here: a
    /// backend with no graph (XRCE) can never answer, so spending the budget
    /// to return `Ok(false)` would report "no publishers appeared" for a
    /// backend that cannot see publishers at all — collapsing "cannot tell
    /// you" into "not there", which is exactly the distinction the ROS 2 divergence rules exist
    /// to keep and which every other method in this family promises to keep.
    ///
    /// `count == 0` is satisfied immediately and without asking the backend —
    /// including on a backend with no graph, because "at least zero" is true
    /// of every graph and needs no discovery to establish.
    pub fn wait_for_publishers(
        &mut self,
        topic_name: &str,
        count: usize,
        timeout: core::time::Duration,
    ) -> Result<bool, NodeError> {
        self.wait_for_endpoints(true, topic_name, count, timeout)
    }

    /// Block until at least `count` subscribers are visible on
    /// `topic_name`. Upstream's `rcl_wait_for_subscribers`. See
    /// [`wait_for_publishers`](Self::wait_for_publishers) for the contract,
    /// and for why `Unsupported` returns rather than waits.
    pub fn wait_for_subscribers(
        &mut self,
        topic_name: &str,
        count: usize,
        timeout: core::time::Duration,
    ) -> Result<bool, NodeError> {
        self.wait_for_endpoints(false, topic_name, count, timeout)
    }

    /// The one loop both `wait_for_*` verbs run — a shared helper rather than
    /// a second spelling, because the pair differs only in which counter it
    /// polls and a copied loop is how the two drift.
    fn wait_for_endpoints(
        &mut self,
        publishers: bool,
        topic_name: &str,
        count: usize,
        timeout: core::time::Duration,
    ) -> Result<bool, NodeError> {
        if count == 0 {
            return Ok(true);
        }
        // `?`, not a swallow: a backend that cannot see the graph says so now.
        if self.count_endpoints(publishers, topic_name)? >= count {
            return Ok(true);
        }
        let spin_interval =
            core::time::Duration::from_millis(super::handles::DEFAULT_SPIN_INTERVAL_MS);
        let max_spins =
            (timeout.as_millis() as u64 / super::handles::DEFAULT_SPIN_INTERVAL_MS).max(1);
        let mut budget = super::handles::WaitBudget::new(max_spins, timeout);
        loop {
            self.spin_once(budget.next_spin_interval(spin_interval));
            if self.count_endpoints(publishers, topic_name)? >= count {
                return Ok(true);
            }
            if !budget.tick() {
                return Ok(false);
            }
        }
    }

    /// Which counter a `wait_for_*` polls. Keeps the boolean's meaning in ONE
    /// place instead of at both call sites.
    fn count_endpoints(&mut self, publishers: bool, topic_name: &str) -> Result<usize, NodeError> {
        if publishers {
            self.count_publishers(topic_name)
        } else {
            self.count_subscribers(topic_name)
        }
    }

    /// Get a mutable reference to an action client core in the arena by entry index.
    ///
    /// # Safety
    /// The caller must ensure that `entry_index` refers to an `ActionClientRawArenaEntry`.
    #[doc(hidden)]
    pub(crate) unsafe fn action_client_core_mut(
        &mut self,
        entry_index: usize,
    ) -> Option<&mut super::action_core::ActionClientCore> {
        let meta = self.entries.get(self.slot_of_raw(entry_index)?)?.as_ref()?;
        if !matches!(meta.kind, EntryKind::ActionClient) {
            return None;
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let entry_ptr = arena_ptr.add(meta.offset)
                as *mut super::arena::ActionClientRawArenaEntry<
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                >;
            Some(&mut (*entry_ptr).core)
        }
    }

    /// Get a mutable reference to a service-client arena entry (Phase 82).
    ///
    /// Returns `None` if `entry_index` doesn't refer to a service client
    /// entry. The default reply buffer size is assumed because the C API
    /// always uses the default — the entry was registered via
    /// `register_service_client_raw_sized::<DEFAULT_RX_BUF_SIZE>`.
    ///
    /// # Safety
    /// `entry_index` must refer to a `ServiceClientRawArenaEntry`.
    pub(crate) unsafe fn service_client_entry_mut(
        &mut self,
        entry_index: usize,
    ) -> Option<&mut super::arena::ServiceClientRawArenaEntry<{ crate::config::DEFAULT_RX_BUF_SIZE }>>
    {
        let meta = self.entries.get(self.slot_of_raw(entry_index)?)?.as_ref()?;
        if !matches!(meta.kind, EntryKind::ServiceClient) {
            return None;
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let entry_ptr = arena_ptr.add(meta.offset)
                as *mut super::arena::ServiceClientRawArenaEntry<
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                >;
            Some(&mut *entry_ptr)
        }
    }

    // ------------------------------------------------------------------
    // issue 1437 / phase-444 — the ARENA half of the granted-QoS read-back.
    //
    // An entity registered with a callback lives in the executor arena, and
    // the C / C++ handle the user holds is then bookkeeping: its inline
    // storage is untouched and the only identity it carries is the entry
    // index. So an accessor that reads the user's own storage answers for
    // the POLL road and returns an absence on the CALLBACK road — which is
    // the road a ported `rclcpp` node takes, i.e. the common one. These
    // three close that reach.
    //
    // Each reads the entry's HANDLE and nothing else, which is why one
    // function per kind serves every entry SHAPE of that kind: every arena
    // entry is `#[repr(C)]` with its handle as the first field (12
    // subscription shapes, 2 service-server, 2 service-client), so
    // `arena_base + offset` IS the handle pointer whatever buffer sizes and
    // callback types the shape was monomorphised with.
    // `service_client_entry_mut` above has to name ONE shape because it
    // reaches past the handle; these do not, and that is the whole
    // difference. `arena::tests::every_arena_entry_begins_with_its_handle`
    // pins the invariant.

    /// The `RmwSubscriber` of an arena-registered subscription, by entry index.
    ///
    /// `None` when `entry_index` names no entry, or names one that is not a
    /// subscription.
    ///
    /// # Safety
    /// `entry_index` must be an index this executor handed out. The borrow is
    /// valid only while the arena is not re-entered.
    #[doc(hidden)]
    pub(crate) unsafe fn subscription_handle(
        &self,
        entry_index: usize,
    ) -> Option<&session::RmwSubscriber> {
        let meta = self.entries.get(self.slot_of_raw(entry_index)?)?.as_ref()?;
        if !matches!(meta.kind, EntryKind::Subscription) {
            return None;
        }
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: `meta.offset` is inside the arena by construction, and every
        // subscription entry shape begins with its `RmwSubscriber`.
        Some(unsafe { &*(arena_ptr.add(meta.offset) as *const session::RmwSubscriber) })
    }

    /// [`Executor::subscription_handle`], mutably — issue 1972: registering a
    /// status-event callback (`Subscription::register_event_callback`) takes
    /// `&mut`, and the C API's subscription is arena-owned.
    ///
    /// Issue 2060 — taking it also makes the readiness scan probe this
    /// subscription's `has_data` on every pass, where its backend polls the
    /// status events (see `entity_status_polled`).
    ///
    /// # Safety
    /// See [`Executor::subscription_handle`]; in addition no other borrow of
    /// the same entry may be live.
    #[doc(hidden)]
    pub(crate) unsafe fn subscription_handle_mut(
        &mut self,
        entry_index: usize,
    ) -> Option<&mut session::RmwSubscriber> {
        let slot = self.slot_of_raw(entry_index)?;
        let meta = self.entries.get(slot)?.as_ref()?;
        if !matches!(meta.kind, EntryKind::Subscription) {
            return None;
        }
        let offset = meta.offset;
        // Issue 2060 — `&mut` to an arena subscriber's handle exists to
        // register a status-event callback, and those events are polled from
        // `has_data`: from now on the scan asks it every pass, not only after
        // an arrival. Marked before the registration is known to succeed; a
        // refused one costs one cheap probe per pass, a missed mark costs the
        // event.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        self.entity_status_polled.set(slot);
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        // SAFETY: as `subscription_handle`; `&mut self` makes the borrow unique.
        Some(unsafe { &mut *(arena_ptr.add(offset) as *mut session::RmwSubscriber) })
    }

    /// The `RmwServiceServer` of an arena-registered service, by entry index.
    ///
    /// # Safety
    /// See [`Executor::subscription_handle`].
    #[doc(hidden)]
    pub(crate) unsafe fn service_server_handle(
        &self,
        entry_index: usize,
    ) -> Option<&session::RmwServiceServer> {
        let meta = self.entries.get(self.slot_of_raw(entry_index)?)?.as_ref()?;
        if !matches!(meta.kind, EntryKind::Service) {
            return None;
        }
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: as above; every service-server entry shape begins with its
        // `RmwServiceServer`.
        Some(unsafe { &*(arena_ptr.add(meta.offset) as *const session::RmwServiceServer) })
    }

    /// The `RmwServiceClient` of an arena-registered client, by entry index.
    ///
    /// # Safety
    /// See [`Executor::subscription_handle`].
    #[doc(hidden)]
    pub(crate) unsafe fn service_client_handle(
        &self,
        entry_index: usize,
    ) -> Option<&session::RmwServiceClient> {
        let meta = self.entries.get(self.slot_of_raw(entry_index)?)?.as_ref()?;
        if !matches!(meta.kind, EntryKind::ServiceClient) {
            return None;
        }
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: as above; both service-client entry shapes begin with their
        // `RmwServiceClient` — the typed one through `ServiceClientSendHeader`,
        // itself `#[repr(C)]` and handle-first.
        Some(unsafe { &*(arena_ptr.add(meta.offset) as *const session::RmwServiceClient) })
    }

    /// Set the executor-level trigger condition.
    ///
    /// Controls which handles must be ready before `spin_once` dispatches
    /// callbacks. Defaults to [`Trigger::Any`](crate::Trigger).
    pub fn set_trigger(&mut self, trigger: Trigger) {
        self.trigger = trigger;
    }

    /// Set the executor data communication semantics.
    ///
    /// Choose between `Direct` (process in place) and `LET`
    /// (snapshot-then-process) semantics. See [`ExecutorSemantics`].
    pub fn set_semantics(&mut self, semantics: ExecutorSemantics) {
        self.semantics = semantics;
    }

    /// Set the invocation mode for a specific handle.
    ///
    /// Controls whether the callback fires on every spin
    /// ([`Always`](InvocationMode::Always)) or only when new data
    /// arrives ([`OnNewData`](InvocationMode::OnNewData), the default).
    pub fn set_invocation(&mut self, id: HandleId, mode: InvocationMode) {
        let slot = self.live_slot(id);
        if let Some(Some(meta)) = self.entries.get_mut(slot) {
            meta.invocation = mode;
        }
    }

    // ========================================================================
    // Arena-based callback registration
    // ========================================================================

    /// Arena bytes claimed by registered entities so far.
    ///
    /// EXACT, not a worst case: the arena is a bump allocator and every
    /// `arena_alloc` charges `size_of::<T>()`, so nothing is reserved per slot.
    /// `ARENA_SIZE` itself is derived the other way — every slot budgeted at
    /// the ActionClient worst case — a known over-provision, and this accessor is
    /// how an image can find out what it actually needs.
    pub fn arena_used(&self) -> usize {
        self.arena_used
    }

    /// Total arena bytes this executor was given.
    ///
    /// The arena is a borrowed slice; where its storage lives is the caller's
    /// choice, not a property of this type. Three answers are real — a `.bss`
    /// static (the C/C++ entries, and the `alloc` constructors since the
    /// named-static backing), the heap (those constructors' fallback), and a stack-declared
    /// `rclc_executor_t`. See `super::backing` and `report_arena_headroom`.
    pub fn arena_capacity(&self) -> usize {
        self.arena.len()
    }

    /// Bump-allocate space for `T` in the arena. Returns the byte offset.
    pub(crate) fn arena_alloc<T>(&mut self) -> Result<usize, NodeError> {
        // Issue 1667 — every region is grain-aligned and at least one free-list
        // node long, so it can be listed when it is released.
        let align = core::mem::align_of::<T>().max(ARENA_GRAIN);
        let size = Self::arena_region_len(core::mem::size_of::<T>());
        if let Some((offset, granted)) = self.arena_take_freed(size, align) {
            crate::boot_report::note_alloc(size, self.arena_used);
            self.note_entry_region(offset, granted);
            return Ok(offset);
        }
        let aligned_offset = (self.arena_used + align - 1) & !(align - 1);
        let new_used = aligned_offset + size;
        if new_used > self.arena.len() {
            // issue 0900 — `BufferTooSmall` is returned by a dozen other paths,
            // so on a target where a return code is all you get, arena
            // exhaustion is indistinguishable from a message that did not fit.
            return Err(self.arena_exhausted(
                core::any::type_name::<T>(),
                size,
                new_used - self.arena.len(),
            ));
        }
        self.arena_used = new_used;
        crate::boot_report::note_alloc(size, new_used);
        self.note_entry_region(aligned_offset, size);
        Ok(aligned_offset)
    }

    /// Issue 1631 — remember the region an ENTRY allocation handed out, for
    /// `emplace_entry` to record. Only the two entry allocators call this; a
    /// callback capture rides inside the entry's trailing region (phase-476
    /// W0), so it is part of what they record.
    fn note_entry_region(&mut self, offset: usize, len: usize) {
        self.pending_region = Some(FreedRegion { offset, len });
    }

    /// Issue 2968 -- give back the region the most recent entry allocation
    /// handed out, for a registration that failed after allocating and before
    /// `emplace_entry` recorded it. The arena returns to the shape it had
    /// before the allocation (`arena_release` coalesces, and a region at the
    /// top goes back to the bump pointer). The caller must have dropped
    /// whatever it had written into the region.
    pub(crate) fn abandon_pending_entry(&mut self) {
        if let Some(r) = self.pending_region.take() {
            self.arena_release(r.offset, r.len);
        }
    }

    /// Issue 1667 — the length a region of `len` requested bytes occupies:
    /// rounded up to the grain, and never shorter than a free-list node.
    const fn arena_region_len(len: usize) -> usize {
        let len = len.next_multiple_of(ARENA_GRAIN);
        if len < ARENA_MIN_REGION {
            ARENA_MIN_REGION
        } else {
            len
        }
    }

    /// Bytes a callback CAPTURE takes in an entry's trailing region: its length
    /// rounded up to the arena's `u64` grain. 0 for no capture.
    ///
    /// phase-476 W0 — a capture used to be a SEPARATE arena allocation
    /// (~~`stow_capture`~~ over ~~`arena_alloc_bytes`~~), which `release_entry` never
    /// gave back: it frees exactly the region `emplace_entry` recorded, and that
    /// was the entry's. Placing the capture at the END of the entry's own
    /// trailing region puts it inside the recorded region, so releasing the
    /// entry releases its capture.
    pub(crate) fn capture_trailing_len(capture: Option<&[u8]>) -> usize {
        match capture {
            Some(b) if !b.is_empty() => b.len().next_multiple_of(core::mem::align_of::<u64>()),
            _ => 0,
        }
    }

    /// Copy a caller's callback CAPTURE to arena offset `at` and return the
    /// context pointer the entry should dispatch with — phase-456 W1, made a
    /// runtime length by W8, made part of the entry's region by phase-476 W0.
    ///
    /// `context` is one pointer. That carries a C++ `[this]` capture and not a
    /// `[this, state]` (two) or a `[obj, method]` (three, because a
    /// pointer-to-member-function is two words on the Itanium ABI) — the
    /// distribution phase-442 W0 measured over this tree and the porting corpus.
    /// So the capture lives in the arena beside the registration that uses it:
    /// arena bytes never move once allocated, and the returned pointer is into
    /// them rather than into anything of the caller's, so the C++ side keeps
    /// nothing.
    ///
    /// `at` must start [`capture_trailing_len`](Self::capture_trailing_len)
    /// bytes the caller's entry allocation reserved for it. `None` and an empty
    /// slice both mean "no capture", and both give the caller's own `context`
    /// straight back, which is every pre-W1 caller.
    pub(crate) fn place_capture(
        &mut self,
        at: usize,
        capture: Option<&[u8]>,
        context: *mut core::ffi::c_void,
    ) -> *mut core::ffi::c_void {
        let bytes = match capture {
            Some(b) if !b.is_empty() => b,
            _ => return context,
        };
        debug_assert!(at + bytes.len() <= self.arena.len());
        // SAFETY: the caller's entry allocation reserved
        // `capture_trailing_len(capture)` bytes at `at` for exactly this, and
        // `bytes` is a caller slice that cannot alias the arena (the arena is
        // borrowed mutably by `self` for the whole call).
        unsafe {
            let dst = (self.arena.as_mut_ptr() as *mut u8).add(at);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            dst as *mut core::ffi::c_void
        }
    }

    /// Bump-allocate space for `T` plus `trailing_bytes` extra bytes.
    ///
    /// Returns `(entry_offset, trailing_offset)`. The trailing region starts
    /// immediately after `T` (aligned to 8 bytes).
    pub(crate) fn arena_alloc_with_trailing<T>(
        &mut self,
        trailing_bytes: usize,
    ) -> Result<(usize, usize), NodeError> {
        let align = core::mem::align_of::<T>().max(ARENA_GRAIN);
        let entry_size = core::mem::size_of::<T>();
        // Issue 1496 — a released region that holds the entry AND its trailing
        // region is reused whole. The trailing region keeps its rule: it starts
        // on a `u64` boundary after the entry, so the request is sized by that.
        let u64_align = core::mem::align_of::<u64>();
        let whole = Self::arena_region_len(entry_size.next_multiple_of(u64_align) + trailing_bytes);
        if let Some((entry_offset, granted)) = self.arena_take_freed(whole, align) {
            let trailing_offset = (entry_offset + entry_size).next_multiple_of(u64_align);
            crate::boot_report::note_alloc(whole, self.arena_used);
            self.note_entry_region(entry_offset, granted);
            return Ok((entry_offset, trailing_offset));
        }
        let entry_offset = self.arena_used.next_multiple_of(align);
        // Trailing region starts on an 8-byte (u64) boundary after the entry.
        let trailing_offset =
            (entry_offset + entry_size).next_multiple_of(core::mem::align_of::<u64>());
        // Issue 1667 — the region ends on the grain and is at least a node.
        let new_used = entry_offset + whole;
        debug_assert!(new_used >= trailing_offset + trailing_bytes);
        if new_used > self.arena.len() {
            // This path reported NOTHING until phase-412's self-report went in,
            // while its sibling `arena_alloc` has named the knob since issue
            // 0900. Half of arena exhaustion was therefore silent -- and it is
            // the half carrying buffered subscriptions and action entries,
            // which is what an island image actually allocates.
            return Err(self.arena_exhausted(
                core::any::type_name::<T>(),
                new_used - entry_offset,
                new_used - self.arena.len(),
            ));
        }
        self.arena_used = new_used;
        crate::boot_report::note_alloc(new_used - entry_offset, new_used);
        self.note_entry_region(entry_offset, new_used - entry_offset);
        Ok((entry_offset, trailing_offset))
    }

    /// The ONE exhaustion path every arena allocator goes through — issues
    /// 0900, 1036, 1496.
    ///
    /// It names the knob (`report_arena_exhausted`), writes the first failure
    /// and its shortfall to the boot record (the only channel a console-less
    /// board has), says whether the failure is a SHAPE problem rather than a
    /// size one (released regions that together hold the request, none of
    /// which alone does), and — where the image asked for it — halts through
    /// the platform's fatal hook, so the record survives instead of the board
    /// running on with an entity missing. Three spellings of this existed, and
    /// the `_with_trailing` one reported nothing until phase-412.
    fn arena_exhausted(&self, entity: &'static str, request: usize, shortfall: usize) -> NodeError {
        super::arena::report_arena_exhausted(
            entity,
            shortfall,
            self.arena_used,
            self.arena.len(),
            self.arena_released(),
            request,
        );
        crate::boot_report::note_alloc_failed(request, shortfall);
        super::arena::arena_exhaustion_is_fatal();
        NodeError::BufferTooSmall
    }

    /// Issue 1667 — read the free-list node at `offset`: `(next, len)`.
    fn arena_hole(&self, offset: usize) -> (usize, usize) {
        // SAFETY: `offset` is a listed free region: in bounds, grain-aligned and
        // at least `ARENA_MIN_REGION` long, written by `arena_set_hole`.
        unsafe {
            let p = (self.arena.as_ptr() as *const u8).add(offset) as *const usize;
            (p.read_unaligned(), p.add(1).read_unaligned())
        }
    }

    /// Issue 1667 — write the free-list node at `offset`.
    fn arena_set_hole(&mut self, offset: usize, next: usize, len: usize) {
        debug_assert!(len >= ARENA_MIN_REGION && offset + len <= self.arena.len());
        // SAFETY: as `arena_hole`; the region is free, so nothing else reads it.
        unsafe {
            let p = (self.arena.as_mut_ptr() as *mut u8).add(offset) as *mut usize;
            p.write_unaligned(next);
            p.add(1).write_unaligned(len);
        }
    }

    /// Point `prev`'s node (or the head, for `ARENA_FREE_NONE`) at `next`.
    fn arena_link(&mut self, prev: usize, next: usize) {
        if prev == ARENA_FREE_NONE {
            self.arena_free_head = next;
        } else {
            let (_, len) = self.arena_hole(prev);
            self.arena_set_hole(prev, next, len);
        }
    }

    /// Issue 1496 / 1667 — first-fit over the free list. Returns the offset and
    /// the length GRANTED, which is the request plus any tail too short to list
    /// on its own: that tail belongs to the allocation, so its release gives it
    /// back. A hole whose alignment slack would be too short to list is skipped
    /// rather than split, for the same reason — no byte is ever orphaned.
    fn arena_take_freed(&mut self, size: usize, align: usize) -> Option<(usize, usize)> {
        let mut prev = ARENA_FREE_NONE;
        let mut cur = self.arena_free_head;
        while cur != ARENA_FREE_NONE {
            let (next, len) = self.arena_hole(cur);
            let start = cur.next_multiple_of(align);
            let head = start - cur;
            let fits = start + size <= cur + len;
            if fits && (head == 0 || head >= ARENA_MIN_REGION) {
                let tail = cur + len - (start + size);
                let granted = if tail < ARENA_MIN_REGION {
                    size + tail
                } else {
                    size
                };
                // What stays listed: the head slack, the tail, both, or neither.
                let mut after = next;
                if tail >= ARENA_MIN_REGION {
                    let t = start + size;
                    self.arena_set_hole(t, after, tail);
                    after = t;
                }
                if head > 0 {
                    self.arena_set_hole(cur, after, head);
                } else {
                    self.arena_link(prev, after);
                }
                return Some((start, granted));
            }
            prev = cur;
            cur = next;
        }
        None
    }

    /// Issue 1496 / 1667 — give a region back. It is inserted in address order
    /// and coalesced with both neighbours, so a loop that frees what it
    /// allocated returns the arena to the shape it had; a hole that then ends
    /// at `arena_used` is handed back to the bump pointer.
    pub(crate) fn arena_release(&mut self, offset: usize, len: usize) {
        debug_assert!(len >= ARENA_MIN_REGION && len.is_multiple_of(ARENA_GRAIN));
        // `pprev` -> `prev` -> [offset] -> `cur`, in address order.
        let mut pprev = ARENA_FREE_NONE;
        let mut prev = ARENA_FREE_NONE;
        let mut cur = self.arena_free_head;
        while cur != ARENA_FREE_NONE && cur < offset {
            pprev = prev;
            prev = cur;
            cur = self.arena_hole(cur).0;
        }
        let (mut start, mut size) = (offset, len);
        let mut next = cur;
        if next != ARENA_FREE_NONE && start + size == next {
            let (after, next_len) = self.arena_hole(next);
            size += next_len;
            next = after;
        }
        if prev != ARENA_FREE_NONE {
            let (_, prev_len) = self.arena_hole(prev);
            if prev + prev_len == start {
                start = prev;
                size += prev_len;
                // `prev` is absorbed: link from ITS predecessor.
                prev = pprev;
            }
        }
        if start + size == self.arena_used {
            // The top of the arena: give it back to the bump pointer.
            self.arena_used = start;
            self.arena_link(prev, next);
            return;
        }
        self.arena_set_hole(start, next, size);
        self.arena_link(prev, start);
    }

    /// Bytes released back to the arena and not yet reused.
    /// Bytes handed back to the bump pointer are not counted: `arena_used`
    /// already went down by them.
    pub fn arena_released(&self) -> usize {
        let mut total = 0;
        let mut cur = self.arena_free_head;
        while cur != ARENA_FREE_NONE {
            let (next, len) = self.arena_hole(cur);
            total += len;
            cur = next;
        }
        total
    }

    /// How many separate holes the free list holds. For tests and
    /// diagnostics.
    pub fn arena_holes(&self) -> usize {
        let mut count = 0;
        let mut cur = self.arena_free_head;
        while cur != ARENA_FREE_NONE {
            count += 1;
            cur = self.arena_hole(cur).0;
        }
        count
    }

    /// Issue 1496 — RELEASE one callback entry: drop the entry in place (its
    /// RMW handles' `Drop`s destroy the backend entities, so nothing stays
    /// advertised), free its callback slot, and give its arena bytes back for
    /// reuse. `false`, touching nothing, when `index` is not a live entry of
    /// `kind`.
    ///
    /// Issue 1631 — the bytes released are the ones `emplace_entry` RECORDED
    /// from the allocator (`CallbackMeta::arena_len`), entry and trailing
    /// region together. 1496's form took the size from the caller, which had
    /// to restate the concrete entry type — impossible for a buffered
    /// subscription (its trailing region is sized at runtime) or a timer (its
    /// closure type is the registering crate's).
    ///
    /// # Safety
    /// No handle naming `index` may be used afterwards: the slot and its bytes
    /// go to the next registration.
    pub(crate) unsafe fn release_entry(&mut self, index: usize, kind: EntryKind) -> bool {
        let live = self
            .entries
            .get(index)
            .and_then(|e| e.as_ref())
            .is_some_and(|m| m.kind == kind);
        if !live {
            return false;
        }
        // Issue 1667 — the entry's own callback is running (it, or something it
        // called, asked for this release). Mark it and let `finish_dispatch` do
        // the release when the callback returns. The handle stops resolving
        // now, so a second request answers `false` and nothing dispatches it.

        if let Some(tag) = self.slot_tags.get(index)
            && tag.flags() & super::types::SlotTag::IN_FLIGHT != 0
        {
            let was = tag.set(super::types::SlotTag::RELEASE_PENDING);
            return was & super::types::SlotTag::RELEASE_PENDING == 0;
        }
        // phase-397 W2 — the slot's next occupant arms (or not) on its own.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        {
            self.entity_attributed.clear(index);
            self.entity_recheck.clear(index);
            self.entity_status_polled.clear(index);
        }
        // Issue 2146 -- the slot's next occupant starts inline and unqueued.
        self.forget_deferred(index);
        let Some(meta) = self.entries[index].take() else {
            return false;
        };
        // SAFETY: the entry was written by its registration and not yet
        // dropped; `drop_fn` matches its concrete type.
        unsafe {
            let data_ptr = (self.arena.as_mut_ptr() as *mut u8).add(meta.offset);
            (meta.drop_fn)(data_ptr);
        }
        // The entry's binding goes; the CONTEXT's budget state stays. It is
        // indexed by sched context, not by entry slot, and other entries may
        // still be bound to it: clearing `sporadic_states[index]` here dropped
        // the budget of whichever context shared the released slot's number.
        self.sched_context_bindings[index] = super::sched_context::SchedContextId(0);
        // phase10-B3 -- a released trigger subscription stops starting routes.
        if matches!(kind, EntryKind::Subscription) {
            super::monitor::route_unbind(self.monitor_table, index);
            super::monitor::deadline_unbind(self.age_table, index);
        }
        if let Some(len) = meta.arena_len.get() {
            self.arena_release(meta.offset, len);
        }
        if let Some(tag) = self.slot_tags.get_mut(index) {
            tag.owner = 0;
            tag.rank = 0;
            tag.group_node = super::types::SlotTag::NO_GROUP_NODE;
            tag.group = super::types::SlotTag::DEFAULT_GROUP;
            tag.reset_flags();
        }
        true
    }

    /// Issue 1667 — mark `slot`'s callback as running, so a release it requests
    /// is deferred rather than dropping the entry under it.
    #[inline]
    pub(super) fn begin_dispatch(slot_tags: &[super::types::SlotTag], slot: usize) {
        if let Some(tag) = slot_tags.get(slot) {
            tag.set(super::types::SlotTag::IN_DISPATCH);
        }
    }

    /// Issue 1705 — `slot`'s entry is not to be touched by the spin thread
    /// this pass: its release is pending (it is never dispatched again), or
    /// (phase-509 P9b item 2) its callback is running, in another worker's
    /// window or below this pass on the same stack. So one callback never
    /// runs twice at once, and a pass never probes or sweeps an entry whose
    /// callback another thread is in.
    #[inline]
    pub(super) fn slot_held(slot_tags: &[super::types::SlotTag], slot: usize) -> bool {
        slot_tags.get(slot).is_some_and(|t| {
            t.flags() & (super::types::SlotTag::RELEASE_PENDING | super::types::SlotTag::IN_FLIGHT)
                != 0
        })
    }

    // #6572 -- a steady-clock timer's state before its dispatch: (elapsed,
    // period), read through the type-erased `TimerHeader` every `TimerEntry`
    // starts with. `None` for anything else, and for a timer on another clock,
    // whose lateness is not in the executor's microseconds.
    fn timer_steady_state(meta: &CallbackMeta, arena_ptr: *mut u8) -> Option<(u64, u64)> {
        if !matches!(meta.kind, EntryKind::Timer) {
            return None;
        }
        // SAFETY: a `Timer` entry's slot holds a `TimerEntry<F>`, whose leading
        // fields are `TimerHeader`'s (both `repr(C)`); this only reads them.
        let hdr = unsafe { &*(arena_ptr.add(meta.offset) as *const super::arena::TimerHeader) };
        matches!(hdr.clock_source, crate::timer::TimerClockSource::Steady)
            .then_some((hdr.elapsed_us, hdr.period_us))
    }

    // #6572 -- when a timer that fired was due, on the executor's clock: the
    // pass's instant less how far the timer ran past its period (the lateness
    // `timer_call_info` computes from the same comparison). A zero-period
    // timer is due whenever it runs.
    fn timer_release_us(
        pre: Option<(u64, u64)>,
        delta_us: u64,
        pass_us: Option<u64>,
    ) -> Option<u64> {
        let (elapsed, period) = pre?;
        let late = if period == 0 {
            0
        } else {
            elapsed.saturating_add(delta_us).saturating_sub(period)
        };
        pass_us?.checked_sub(late)
    }

    // #6572 / #6328 -- one job ended in any dispatch path: judge its response
    // against its SchedContext's deadline, then record it in its counters.
    // `span` is the dispatch's (start, end) on a real clock; a job judged
    // with no span is never judged. Returns whether it missed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_job(
        &mut self,
        i: usize,
        did_work: bool,
        span: Option<(u64, u64)>,
        timer_release: Option<u64>,
        misses: &mut heapless::Vec<super::monitor::Violation, { super::monitor::MAX_VIOLATIONS }>,
        skipped_scs: &mut u64,
    ) -> bool {
        let Some(c) = self.callback_counters.get_mut(i) else {
            return false;
        };
        if did_work && let Some(release) = timer_release {
            c.mark_released(release);
        }
        let response = span.map(|(start, end)| c.response_us(start, end));
        let mut missed = false;
        if did_work && let (Some(response_us), Some((_, end))) = (response, span) {
            let sc_idx = self
                .sched_context_bindings
                .get(i)
                .map_or(usize::MAX, |b| b.0 as usize);
            missed = check_deadline_miss(
                self.sched_contexts.get(sc_idx).and_then(|s| s.as_ref()),
                sc_idx,
                response_us,
                misses,
                skipped_scs,
                self.fault_fn,
                self.reaction_hook,
                end,
            );
        }
        if let Some(c) = self.callback_counters.get_mut(i) {
            c.record(did_work, span, missed);
        }
        missed
    }

    // #6328 -- stamp each slot in `ready` as first seen at `now_us` (a stamp
    // already standing is kept: the job has not run since).
    fn mark_ready_slots(
        counters: &mut [super::callback_counters::CallbackCounters],
        ready: super::slot_mask::SlotMask,
        now_us: u64,
    ) {
        for i in ready.iter_ones() {
            if let Some(c) = counters.get_mut(i) {
                c.mark_ready(now_us);
            }
        }
    }

    /// phase-509 P3 (RFC-0108 D2) -- after a callback, merge what became
    /// ready while it ran into this pass's ready set, so the next pick is
    /// from the set as it is now.
    ///
    /// - An attributed slot's arrival (its bit in the ready word) joins.
    /// - With [`Self::set_reprobe_each_callback`], a slot that cannot be
    ///   attributed is probed (`has_data`) and joins when it has data.
    /// - A slot the pass already `settled` (queued, dispatched or held back by
    ///   a gate) does not join: it runs at most once per pass. An arrival for
    ///   one is kept for the next pass's scan.
    /// - A slot whose context gates its dispatch (a sporadic budget, a
    ///   time-triggered window) waits for the next pass, where the scan
    ///   applies the gate.
    fn merge_mid_pass(
        &mut self,
        fifo: &mut super::ready_set::RankedFifoSet<{ MAX_CALLBACK_SLOTS }>,
        edf: &mut super::ready_set::BucketedEdfSet<
            { super::sched_context::Priority::COUNT },
            { MAX_CALLBACK_SLOTS },
        >,
        settled: &mut super::slot_mask::SlotMask,
        arena_ptr: *mut u8,
        band_mask: super::slot_mask::SlotMask,
    ) {
        use super::slot_mask::SlotMask;
        let mut fresh = SlotMask::EMPTY;
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        let attributed = self.entity_attributed;
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        let attributed = SlotMask::EMPTY;
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        {
            // phase-509 P9b item 2 -- this band's arrivals only.
            let arrived = self
                .wake_ctx
                .as_ref()
                .map_or(SlotMask::EMPTY, |ctx| take_band_bits(&ctx.ready, band_mask))
                & attributed;
            // Kept for the next pass: its scan asks `has_data` (the bit has
            // left the word, and its wake already ended no park early).
            self.entity_recheck |= arrived & *settled;
            fresh |= arrived.and_not(*settled);
        }
        if self.reprobe_each_callback {
            let mut probes: u32 = 0;
            for (i, meta) in self.entries.iter().enumerate() {
                let bit = SlotMask::bit(i);
                let Some(meta) = meta else { continue };
                if (*settled | attributed | fresh).intersects(bit)
                    || !band_mask.intersects(bit)
                    || matches!(meta.kind, EntryKind::Timer | EntryKind::GuardCondition)
                    || matches!(meta.invocation, InvocationMode::Always)
                    || Self::slot_held(self.slot_tags, i)
                {
                    continue;
                }
                probes = probes.wrapping_add(1);
                // SAFETY: as the readiness scan's probe: `meta.offset` is this
                // live entry's arena slot, and `has_data` only reads it.
                if unsafe { (meta.has_data)(arena_ptr.add(meta.offset) as *const u8) } {
                    fresh |= bit;
                }
            }
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            {
                self.readiness_probes = self.readiness_probes.wrapping_add(probes);
            }
            #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
            let _ = probes;
        }
        // #6328 -- as at the scan: first seen now, before any deferral.
        if !fresh.is_empty()
            && let Some(clock) = self.clock_us_fn
        {
            Self::mark_ready_slots(self.callback_counters, fresh, clock());
        }
        // Issue 2146 -- a deferred slot that became ready mid-pass is queued,
        // not joined to the pass.
        if self.deferred_mask.intersects(fresh) {
            fresh = self.defer_ready(fresh);
        }
        if fresh.is_empty() {
            return;
        }
        if !self.age_table.is_empty() {
            super::monitor::credit_arrivals(self.age_table, fresh);
        }
        for i in fresh.iter_ones() {
            let bit = SlotMask::bit(i);
            if self.entries.get(i).is_none_or(|e| e.is_none()) || Self::slot_held(self.slot_tags, i)
            {
                #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
                {
                    self.entity_recheck |= bit & attributed;
                }
                continue;
            }
            let sc_idx = self.sched_context_bindings[i].0 as usize;
            let sc = self.sched_contexts.get(sc_idx).and_then(|s| s.as_ref());
            let class = sc.map_or(super::sched_context::SchedClass::Fifo, |sc| sc.class);
            let priority = sc.map_or(super::sched_context::Priority::Normal, |sc| sc.priority);
            let windowed = self.major_frame_us > 0
                && sc.is_some_and(|sc| sc.tt_window_duration_us.get().is_some());
            if matches!(class, super::sched_context::SchedClass::Sporadic) || windowed {
                #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
                {
                    self.entity_recheck |= bit & attributed;
                }
                continue;
            }
            let is_edf = matches!(class, super::sched_context::SchedClass::Edf);
            let job = super::types::ActiveJob {
                sort_key: if is_edf {
                    sc.and_then(|sc| sc.deadline_us.get())
                        .map_or(u32::MAX, |nz| nz.get())
                } else {
                    i as u32
                },
                desc_idx: i as super::types::DescIdx,
            };
            if is_edf {
                let _ = edf.insert_into(priority.index(), job);
            } else {
                let rank = self.slot_tags.get(i).map_or(0, |t| t.rank);
                let _ = fifo.insert_at(priority.dispatch_level(rank), job);
            }
            *settled |= bit;
            // As the scan does: a ready attributed slot is asked again next
            // spin, since one dispatch may leave data behind.
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            {
                self.entity_recheck |= bit & attributed;
            }
        }
    }

    /// Issue 1667 — `slot`'s callback has returned. Complete a release it
    /// requested while running.
    pub(super) fn finish_dispatch(&mut self, slot: usize) {
        let Some(tag) = self.slot_tags.get(slot) else {
            return;
        };
        // phase-509 P9b item 2 -- a cancel or reset deferred behind this
        // callback first, while the entry is still marked running.
        if tag.flags()
            & (super::types::SlotTag::CANCEL_PENDING | super::types::SlotTag::RESET_PENDING)
            != 0
        {
            self.apply_deferred_timer_op(slot);
        }
        let Some(tag) = self.slot_tags.get(slot) else {
            return;
        };
        let was = tag.clear(super::types::SlotTag::IN_DISPATCH);
        if was & super::types::SlotTag::RELEASE_PENDING != 0 {
            self.complete_deferred_release(slot);
        }
    }

    /// Issue 1667 / 1705 — finish a release that was deferred while a dispatch
    /// of the entry was in flight, if none is any more. A no-op while one still
    /// is: `reap_deferred_releases` retries.
    fn complete_deferred_release(&mut self, slot: usize) {
        let Some(tag) = self.slot_tags.get(slot) else {
            return;
        };
        let f = tag.flags();
        if f & super::types::SlotTag::RELEASE_PENDING == 0
            || f & super::types::SlotTag::IN_FLIGHT != 0
        {
            return;
        }
        if let Some(kind) = self
            .entries
            .get(slot)
            .and_then(|e| e.as_ref())
            .map(|m| m.kind)
        {
            // SAFETY: the release was requested through a generation-checked
            // handle, and `resolve_handle` has refused the slot since; no
            // dispatch holds the entry (`IN_FLIGHT` is clear).
            let _ = unsafe { self.release_entry(slot, kind) };
        }
    }

    /// Issue 1705 — complete every deferred release whose last dispatch has
    /// finished. `finish_dispatch` completes one deferred behind a callback
    /// on the spin thread when it returns; this is the backstop at the top
    /// of every `spin_once` (it served the retired OS-priority worker pool,
    /// whose worker could not touch the executor, phase-509 P11).
    pub(crate) fn reap_deferred_releases(&mut self) {
        for slot in 0..self.slot_tags.len() {
            if self.slot_tags[slot].flags() & super::types::SlotTag::RELEASE_PENDING != 0 {
                self.complete_deferred_release(slot);
            }
        }
    }

    /// Issue 1631 — release a SUBSCRIPTION entry, whatever registration shape
    /// made it (typed, raw, in-place, buffered, with-info). See
    /// `release_entry` (crate-private): the entry is dropped, so its
    /// subscriber leaves the graph; its slot and arena bytes are reused by the
    /// next registration. `false`, touching nothing, when `handle` is not a
    /// live subscription.
    ///
    /// # Safety
    /// No copy of `handle` may be used afterwards — the slot is handed to the
    /// next registration, which may be of any kind.
    pub(crate) unsafe fn release_subscription(&mut self, handle: HandleId) -> bool {
        match self.resolve_handle(handle) {
            Some(slot) => unsafe { self.release_entry(slot, EntryKind::Subscription) },
            None => false,
        }
    }

    /// Issue 1631 — release a TIMER entry; the timer's callback (and anything
    /// its closure captured) is dropped and never fires again. As
    /// [`release_subscription`](Self::release_subscription).
    ///
    /// # Safety
    /// As [`release_subscription`](Self::release_subscription).
    pub(crate) unsafe fn release_timer(&mut self, handle: HandleId) -> bool {
        match self.resolve_handle(handle) {
            Some(slot) => unsafe { self.release_entry(slot, EntryKind::Timer) },
            None => false,
        }
    }

    /// Issue 1631 — release a SERVICE SERVER entry; the server leaves the
    /// graph. As [`release_subscription`](Self::release_subscription).
    ///
    /// # Safety
    /// As [`release_subscription`](Self::release_subscription).
    pub(crate) unsafe fn release_service(&mut self, handle: HandleId) -> bool {
        match self.resolve_handle(handle) {
            Some(slot) => unsafe { self.release_entry(slot, EntryKind::Service) },
            None => false,
        }
    }

    /// Issue 1631 — release a SERVICE CLIENT entry; the client leaves the
    /// graph and any reply it was waiting for is abandoned with it. As
    /// [`release_subscription`](Self::release_subscription).
    ///
    /// # Safety
    /// As [`release_subscription`](Self::release_subscription).
    pub(crate) unsafe fn release_service_client(&mut self, handle: HandleId) -> bool {
        match self.resolve_handle(handle) {
            Some(slot) => unsafe { self.release_entry(slot, EntryKind::ServiceClient) },
            None => false,
        }
    }

    /// Issue 1667 — release a GUARD CONDITION entry: its callback is dropped and
    /// `spin_once` stops polling it; the slot and its arena bytes go to the next
    /// registration.
    ///
    /// Unlike the other release verbs this one has a contract a generation
    /// cannot discharge. The [`GuardCondition`] trigger handle holds a pointer
    /// to the flag INSIDE the entry, and it is `Clone` + `Send`, so a clone on
    /// another thread (an ISR, a worker) would write into whatever reuses those
    /// bytes. The C++ `GuardCondition` is non-copyable and the one holder of its
    /// trigger handle, which is why its destructor can call this.
    ///
    /// # Safety
    /// No [`GuardCondition`] trigger handle for this entry — the one
    /// registration returned, or any clone of it — may be used afterwards.
    pub(crate) unsafe fn release_guard_condition(&mut self, handle: HandleId) -> bool {
        match self.resolve_handle(handle) {
            Some(slot) => unsafe { self.release_entry(slot, EntryKind::GuardCondition) },
            None => false,
        }
    }

    /// Find the next free entry slot index.
    pub(crate) fn next_entry_slot(&self) -> Result<usize, NodeError> {
        self.entries
            .iter()
            .position(|e| e.is_none())
            // Issue 0095 — the callback-entry table (`NROS_EXECUTOR_MAX_CBS`,
            // default 4) is full. Distinct from `BufferTooSmall` so the register
            // seam can tell the user to raise the knob.
            .ok_or(NodeError::ExecutorFull)
    }

    /// Install a finished [`CallbackMeta`] into its slot.
    ///
    /// phase-8 (`docs/design/callback_tracing.rst`) — the ONE choke point
    /// every registration site funnels through, so the
    /// nros_callback_register(handle, kind, name) event is emitted once,
    /// here, rather than at the 25 sites that build a `CallbackMeta`. The
    /// design's registration half is deliberately EXHAUSTIVE across every
    /// `EntryKind` even though the leaf hooks are staged: a callback that was
    /// registered but never observed then prints as "registered, not
    /// instrumented" instead of being silently absent, so an incomplete hook
    /// set announces itself in the output rather than looking like a
    /// measurement.
    ///
    /// It is the assignment — not [`next_entry_slot`](Self::next_entry_slot)
    /// — because a slot is claimed BEFORE the fallible work (session lookup,
    /// arena allocation, handle creation) that can still return `Err`.
    /// Emitting at slot-claim time would announce callbacks that do not
    /// exist.
    pub(crate) fn emplace_entry(
        &mut self,
        slot: usize,
        mut meta: CallbackMeta,
        name: TraceName<'_>,
    ) {
        // Issue 1631 — record the region the entry's allocation handed out,
        // so `release_entry` gives back exactly that. Matched on the OFFSET so
        // a stale region (a registration that failed after allocating) is
        // never attributed to a different entry.
        meta.arena_len = match self.pending_region.take() {
            Some(r) if r.offset == meta.offset => super::arena::ArenaLen::new(r.len),
            _ => super::arena::ArenaLen::UNRECORDED,
        };
        trace_register(slot, meta.kind, name);
        // phase10-B3 -- a subscription on a route's trigger topic is the
        // route's trigger. The table is installed before any node exists.
        if let (EntryKind::Subscription, TraceName::Text(topic)) = (meta.kind, &name) {
            super::monitor::route_bind(self.monitor_table, topic, slot);
        }
        // phase-463 W7 — the slot's identity for the host profile, keyed on the
        // arena base the dispatch sees (stable for the executor's life).
        #[cfg(feature = "profile-mode")]
        super::profile::on_register(self.arena.as_ptr() as usize, slot, meta.kind, name);
        self.entries[slot] = Some(meta);
        // Issue 2018 -- the registering level's own context (0, the default,
        // when it has none); a node or group binding still overrides it.
        if let Some(b) = self.sched_context_bindings.get_mut(slot) {
            *b = super::sched_context::SchedContextId(self.worker.registering_sched);
        }
        // phase-476 W0 — a new occupant gets a new generation, so every handle
        // issued for the slot's previous occupant stops resolving. Owner is
        // cleared; a registration made for a node sets it after this
        // (`set_entry_owner`).
        if let Some(tag) = self.slot_tags.get_mut(slot) {
            tag.generation = tag.next_generation();
            tag.owner = 0;
            tag.rank = 0;
            // No callback group until a node registration names one
            // (`apply_node_default_sched`).
            tag.group_node = super::types::SlotTag::NO_GROUP_NODE;
            tag.group = super::types::SlotTag::DEFAULT_GROUP;
            // phase-509 P9b item 4 -- the level being set up owns it.
            tag.level = self.worker.registering_level;
            tag.reset_flags();
        }
        // #6328 -- a new occupant starts with no jobs: the old occupant's
        // counters are not this callback's.
        if let Some(c) = self.callback_counters.get_mut(slot) {
            *c = super::callback_counters::CallbackCounters::default();
        }
    }

    /// The per-callback counters, indexed by callback slot.
    ///
    /// The slot is the handle the callback trace's `register` event names, and
    /// [`HandleId::slot`](super::HandleId::slot) of the handle registration
    /// returned. A slot's record restarts when the slot is given to a new
    /// callback. See [`CallbackCounters`](super::CallbackCounters) for what
    /// each number is, including why a response time is a lower bound.
    pub fn callback_counters(&self) -> &[super::callback_counters::CallbackCounters] {
        self.callback_counters
    }

    /// phase-397 W2 — register `slot`'s entity with THIS executor's wake
    /// context, through `register` (the entry handle's `register_waker`).
    ///
    /// Called by every subscription, service and client registration AFTER
    /// the entry is written into the arena: the handle's address is stable
    /// from then on, and a backend that keeps a pointer into the handle (the
    /// cffi route's per-entity `user_data`) must not see it move.
    ///
    /// Records whether the backend accepted it in `entity_attributed`. A
    /// backend that cannot attribute an arrival returns `false`, and the
    /// session-scoped wake keeps covering that entry. Without the async wake
    /// primitive, or without `rmw-cffi`, there is nothing to wake and this does
    /// nothing.
    #[allow(unused_variables, unused_mut)]
    pub(crate) fn arm_entity_wake(
        &mut self,
        slot: usize,
        register: impl FnOnce(&core::task::Waker) -> bool,
    ) {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        {
            if self.node_wake.is_none() || slot >= super::entity_wake::SLOTS {
                return;
            }
            self.wake_ctx_ptr();
            let Some(waker) = self
                .wake_ctx
                .as_ref()
                .and_then(|ctx| super::entity_wake::waker(ctx, slot))
            else {
                return;
            };
            if register(&waker) {
                self.entity_attributed.set(slot);
                // W3 — the backend replays nothing that arrived before this
                // call, so the first spin asks `has_data` once.
                self.entity_recheck.set(slot);
            } else {
                self.entity_attributed.clear(slot);
                self.entity_recheck.clear(slot);
            }
        }
    }

    /// [`arm_entity_wake`](Self::arm_entity_wake) for the entry of type `T`
    /// at arena `offset`: the one place a registration site's entry is read
    /// back to reach its handle.
    ///
    /// # Safety
    ///
    /// A `T` was written at `offset` and is the live occupant of `slot`. It
    /// stays at that address until its release, which drops the handle (and
    /// with it the backend's registration) first.
    pub(crate) unsafe fn arm_entry_wake<T>(
        &mut self,
        slot: usize,
        offset: usize,
        register: impl FnOnce(&T, &core::task::Waker) -> bool,
    ) {
        let entry = self
            .arena
            .as_ptr()
            .cast::<u8>()
            .wrapping_add(offset)
            .cast::<T>();
        // SAFETY: the caller's contract — a live `T` at `offset`.
        self.arm_entity_wake(slot, |w| register(unsafe { &*entry }, w));
    }

    /// The ready words' first 64 slots, taken: every slot below 64 an
    /// attributed arrival marked since the last take (a slot above stays in
    /// its word; [`Self::take_entity_ready_mask`] takes every slot).
    /// `spin_once` consumes the words (W3), so a caller that also spins sees
    /// only what arrived since the last spin. Tests only.
    #[doc(hidden)]
    pub fn take_entity_ready_bits(&self) -> u64 {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(ctx) = self.wake_ctx.as_ref() {
            return ctx
                .ready
                .take_masked(super::slot_mask::SlotMask::from_word0(u64::MAX))
                .word(0);
        }
        0
    }

    /// [`Self::take_entity_ready_bits`] over every slot.
    #[allow(dead_code)] // tests only
    pub(crate) fn take_entity_ready_mask(&self) -> super::slot_mask::SlotMask {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(ctx) = self.wake_ctx.as_ref() {
            return ctx.ready.take();
        }
        super::slot_mask::SlotMask::EMPTY
    }

    /// The slots below 64 whose backend accepted an entity waker
    /// ([`Self::entity_attributed_mask`] names every slot).
    #[doc(hidden)]
    pub fn entity_attributed_slots(&self) -> u64 {
        self.entity_attributed_mask().word(0)
    }

    /// The slots whose backend accepted an entity waker.
    pub(crate) fn entity_attributed_mask(&self) -> super::slot_mask::SlotMask {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        return self.entity_attributed;
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        super::slot_mask::SlotMask::EMPTY
    }

    /// How many `has_data` calls the readiness scan has made
    /// (wrapping). An attributed slot's readiness comes from its arrival bit,
    /// so a spin over attributed entries alone adds nothing here. Tests only;
    /// `0` in a build with no entity wake, where it is not counted.
    #[doc(hidden)]
    pub fn readiness_probe_count(&self) -> u32 {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        return self.readiness_probes;
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        0
    }

    /// Probe the slots whose backend cannot
    /// attribute an arrival (XRCE, uORB) after every callback, so one made
    /// ready by a callback runs in the same pass, in rank order, instead of
    /// at the next pass's scan. Pushed readiness joins mid-pass either way.
    /// The default is `REPROBE_EACH_CALLBACK_DEFAULT` (in `executor/spin.rs`); the
    /// host measurement that chose it is recorded beside that constant.
    pub fn set_reprobe_each_callback(&mut self, on: bool) {
        self.reprobe_each_callback = on;
    }

    /// phase-476 W0 — the handle for the CURRENT occupant of `slot`. Every
    /// registration returns this, after `emplace_entry` has stamped the slot.
    pub(crate) fn handle_for(&self, slot: usize) -> HandleId {
        let generation = self.slot_tags.get(slot).map_or(0, |t| t.generation);
        HandleId::new(slot, generation)
    }

    /// The slot `id` names, if and only if `id` was
    /// issued for the entry that occupies it NOW. A handle whose entry was
    /// released, or whose slot has since been taken by another registration of
    /// any kind, answers `None`, never the next occupant.
    pub fn resolve_handle(&self, id: HandleId) -> Option<usize> {
        let slot = id.slot();
        let live = self.entries.get(slot).is_some_and(|e| e.is_some())
            && self
                .slot_tags
                .get(slot)
                .is_none_or(|t| t.flags() & super::types::SlotTag::RELEASE_PENDING == 0);
        // Generation 0 is `HandleId::for_owned_slot`: a uniquely-owned holder
        // naming its own live slot. Every ISSUED handle carries >= 1.
        let current = id.generation() == 0
            || self
                .slot_tags
                .get(slot)
                .is_some_and(|t| t.generation == id.generation());
        (live && current).then_some(slot)
    }

    /// Issue 1703 — the slot behind a by-index accessor's `entry_index`
    /// argument, which callers hand in in TWO spellings: a bare slot (nros-c's
    /// stored `arena_entry_index`, `node_runtime`'s resolved slot, an action's
    /// owned slot) or the PACKED handle an FFI issued (`HandleId::to_raw`,
    /// what nros-cpp's `handle_id_` and nros-c's `subscription.handle_id`
    /// hold since phase-476 W0). A bare slot has generation 0, so both decode
    /// through [`HandleId::from_raw`] and resolve here: the slot for a live
    /// entry, generation-checked when one was issued, `None` for a stale or
    /// foreign handle.
    ///
    /// The five accessors indexed `entries` with the argument as given. W0 made
    /// the FFI value a packed `(generation << 16) | slot`, so every packed
    /// caller read past the table and got `None` — `async_send_request` on a
    /// C++ callback client returned `INVALID_ARGUMENT` on every call, and the
    /// granted-QoS read-backs answered for no entity.
    fn slot_of_raw(&self, entry_index: usize) -> Option<usize> {
        self.resolve_handle(HandleId::from_raw(entry_index))
            .filter(|&slot| !self.running_elsewhere(slot))
    }

    /// Whether the by-index accessors answer `None` for `entry_index` only
    /// because its callback is running in another thread's window -- a live
    /// entry the caller may use once that callback returns, as opposed to a
    /// stale or foreign handle. The FFI answers "try again" for it, never
    /// "not initialised".
    // Issue 2855.
    pub(crate) fn entry_busy_elsewhere(&self, entry_index: usize) -> bool {
        self.resolve_handle(HandleId::from_raw(entry_index))
            .is_some_and(|slot| self.running_elsewhere(slot))
    }

    /// phase-476 W0 — [`resolve_handle`](Self::resolve_handle) as an index that
    /// is OUT OF RANGE for a stale handle, so an existing `entries.get(..)`
    /// chain answers `None` for it with no further change.
    ///
    /// phase-509 P9b item 2 -- also out of range while the entry's callback
    /// runs in another thread's window (`running_elsewhere`): the accessors
    /// that go through here touch the entry's arena data, which that callback
    /// owns until it returns. The caller sees what a stale handle gets, and
    /// may retry once the callback has returned.
    pub(crate) fn live_slot(&self, id: HandleId) -> usize {
        self.resolve_handle(id)
            .filter(|&slot| !self.running_elsewhere(slot))
            .unwrap_or(usize::MAX)
    }

    /// phase-476 W0 — record that `node` registered the entry `id` names, so
    /// [`release_node`](Self::release_node) can find it. `false` when `id` is
    /// stale.
    pub(crate) fn set_entry_owner(&mut self, id: HandleId, node: crate::executor::NodeId) -> bool {
        let Some(slot) = self.resolve_handle(id) else {
            return false;
        };
        let Ok(biased) = u8::try_from(node.index() + 1) else {
            return false;
        };
        self.slot_tags[slot].owner = biased;
        true
    }

    /// phase-476 W0 — release every entry `node` registered, whatever its kind.
    /// Returns how many were released.
    ///
    /// This is what a node's destruction calls. A C++ callback's capture is
    /// copied into the arena and commonly holds the node's `this`, so an entry
    /// that outlived its node would dispatch into freed memory.
    ///
    /// # Safety
    /// No handle to any of those entries may be used afterwards except through
    /// a lookup that checks the generation ([`resolve_handle`](Self::resolve_handle)),
    /// which every public lookup on this type does.
    pub(crate) unsafe fn release_node(&mut self, node: crate::executor::NodeId) -> usize {
        let Ok(biased) = u8::try_from(node.index() + 1) else {
            return 0;
        };
        let mut released = 0;
        for slot in 0..self.entries.len() {
            if self.slot_tags.get(slot).is_some_and(|t| t.owner == biased) {
                let kind = match self.entries[slot].as_ref() {
                    Some(m) => m.kind,
                    None => continue,
                };
                // SAFETY: forwarded from this function's contract.
                if unsafe { self.release_entry(slot, kind) } {
                    released += 1;
                }
            }
        }
        released
    }

    /// Open a subscription: claim a slot, resolve the node's identity, create
    /// the backend subscriber, and answer the in-place question ONCE.
    ///
    /// **phase-456 W8 — the one prologue.** Every registration that creates its
    /// own subscriber goes through here, in every language. The two callers
    /// that do not are the two that cannot: `add_arena_subscription_callback`
    /// is handed a subscriber someone else built (uORB needs a
    /// `&'static orb_metadata`, which no `TopicInfo` can express), so there is
    /// no topic to resolve and no session to reach — a fourth axis under issue
    /// 1319's rows that W8's three-axis decomposition did not predict: WHO
    /// CREATED THE SUBSCRIBER. It is a real axis, it is orthogonal to the other
    /// three, and it has exactly one member.
    ///
    /// Everything downstream of this function differs per delivery shape: the
    /// arena entry's type, its `try_process`, and whether it has a receive
    /// region at all. That part is irreducible and stays at the call site.
    pub(crate) fn open_subscription(
        &mut self,
        req: &SubscriptionRequest<'_>,
    ) -> Result<SubscriptionOpen, NodeError> {
        let slot = self.next_entry_slot()?;
        let (node_name, ns, session_idx) = self.entity_identity(req.node_id)?;
        let mut topic = TopicInfo::new(req.topic_name, req.type_name, req.type_hash)
            .with_domain(self.domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            topic = topic.with_node_name(&node_name);
        }
        // The `/clock` subscription the `use_sim_time` reconciliation installs
        // is the runtime's own, so it says so, and the declared inventory
        // below exempts it.
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if self.sim_time_installing {
            topic = topic.with_runtime_created(true);
        }
        // Phase 231 (RFC-0038) / phase-402 W2 — hand the backend a
        // receive-buffer size so it can size-class its receive storage
        // (zenoh-pico: small vs large). Only when the caller actually stated
        // one: `with_rx_buffer_hint(0)` would be a claim of "zero bytes", not
        // "no opinion".
        if let Some(hint) = req.backend_hint {
            if hint != 0 {
                topic = topic.with_rx_buffer_hint(hint);
            }
        }
        // phase-454 W10/W13 — the depth this registration asks for against the
        // depth this system DECLARED for the topic. Before the backend call AND
        // before the arena claim, so the region this registration takes and the
        // one the build reserved are the same number; unchanged when nothing
        // was declared, which is every image with no contract sidecar. See
        // `declared_qos::honour` for why Rust TAKES the declared depth where C
        // and C++ assert it at the call site.
        //
        // phase-456 W8 — this used to be `declared_qos::check` here and
        // `honour` in each of the twelve hand-rolled prologues this function
        // replaced. Collapsing them onto `check` would have silently reverted
        // W13 for every Rust registration: `check` validates and returns, while
        // `honour` REWRITES the depth the backend is then given. One consulting
        // site is the point of this function, and it has to be the honouring
        // one.
        let qos = crate::declared_qos::honour(topic.type_name, topic.name, req.qos)?;
        // phase-519 W3b (RFC-0074) — the subscription's declared arrival rate,
        // for a backend that paces delivery itself (XRCE asks its agent for
        // `rate_hz x rx_buffer_hint` bytes a second). Unchanged when nothing
        // was declared.
        let topic = crate::declared_qos::with_declared_arrival_rate(topic);
        // The declared endpoint inventory, at the one prologue every
        // subscription registration that builds its own subscriber shares,
        // in every language. Kept once the backend has created it.
        let claim = crate::declared_inventory::admit(
            crate::declared_inventory::InventoryKind::Subscription,
            &topic,
            |source| self.resolve_entity_name_for(&node_name, &ns, source),
        )?;
        let age_table = self.age_table;
        let (handle, deadline_row) = {
            let session = self
                .session_at_mut(session_idx)
                .ok_or(NodeError::BackendMismatch)?;
            // phase-462 W5b — a contract `deadline` the backend cannot judge
            // is judged by the silence rule instead, never dropped silently and
            // never a boot refusal (`monitor::admit_contract_deadline`).
            let (qos, deadline_row) = super::monitor::admit_contract_deadline(
                qos,
                nros_rmw::Session::supported_qos_policies(session),
                age_table,
                req.topic_name,
            );
            let handle = session
                .create_subscription(&topic, qos)
                .map_err(NodeError::Transport)?;
            (handle, deadline_row)
        };
        claim.keep();
        if let Some(row) = deadline_row {
            row.cell
                .deadline_slot
                .store(slot as u32 + 1, core::sync::atomic::Ordering::Relaxed);
            nros_log::log_info!(
                nros_log::get_logger("nros_node"),
                "qos: subscription '{}' deadline {} ms is judged by silence-runtime \
                 (the backend does not judge it)",
                req.topic_name,
                row.deadline_ms
            );
        }
        // Phase 231 Wave 0.2 (RFC-0038), phase-456 W8 — THE consulting site.
        // Deliberately `&&`-guarded by the delivery shape rather than by the
        // language: a shape that must hand the callback more than borrowed
        // bytes cannot use the capability however capable the backend is.
        let in_place = req.in_place_capable && {
            use nros_rmw::Subscription as _;
            handle.supports_process_in_place()
        };
        // phase-457 W3 — tell a metadata probe what this CALL SITE answered.
        //
        // `req.in_place_capable` and NOT `in_place`: the conjunction above
        // includes the backend a probe links, which is the RECORDING backend and
        // not the one the image ships. The sizing descriptor knows the shipped
        // backend from the image's `rmw` name and composes the two halves
        // itself; what it cannot see is this half, which is why nine of the
        // eleven registration entry points were previously credited with a
        // capability they do not have (issue 1340).
        //
        // AFTER the backend call, so a registration that failed reports
        // nothing — a row for a subscription that does not exist would raise the
        // probe's count, and an over-count of subscriptions is a real cost in
        // every pool that derives from it.
        #[cfg(feature = "registration-observer")]
        super::registration_observer::observe(super::registration_observer::ObservedRegistration {
            topic: topic.name,
            type_name: topic.type_name,
            in_place_capable: req.in_place_capable,
            // Issue 1648 -- the slot this registration is about to claim, read
            // off the request rather than inferred: `DEFAULT_RX_BUF_SIZE`
            // (`RX_BUF`) is the closure buffer (`unbounded`), anything else a
            // stated bound.
            claims_closure_buffer: req.slot_bytes == crate::config::DEFAULT_RX_BUF_SIZE,
        });
        Ok(SubscriptionOpen {
            slot,
            handle,
            qos,
            in_place,
            slot_bytes: req.slot_bytes,
        })
    }

    /// Typed buffered subscription core (the `node_mut(id).subscription(t)
    /// .typed::<M>()` builder lowers here). Routes the typed subscription
    /// through the [`NodeId`]'s session + identity (rclcpp `add_node` pattern).
    ///
    /// Phase 403 W2 -- `rx_bytes` says how many bytes each buffer slot claims
    /// from the arena.
    ///
    /// phase-392 W3c -- `Some(n)` is verbatim; **`None` now means DERIVE from
    /// `M`**, falling back to `RX_BUF` only where no bound is reachable (an
    /// unbounded type, or a backend whose `MessageForRmw` carries no schema).
    /// It used to mean `RX_BUF` unconditionally, so a subscription that named no
    /// number was charged the global for every slot and a consumer who did not
    /// know `.rx_buffer_from_type()` existed paid it silently. The opt-out is
    /// now the explicit one: `.rx_buffer::<N>()` passes `Some(N)`.
    ///
    /// It is a RUNTIME `usize` and not a second const generic because on THIS
    /// path `RX_BUF` was never an array length -- it reaches
    /// `buffered_region_size`, `TripleBuffer::init` and `SpscRing::init`, all of
    /// which take a plain `usize`. That is the only reason W2's per-type sizing
    /// is expressible here at all: `Sub<{ M::BOUND }>` is
    /// `error: generic parameters may not be used in const operations` on stable
    /// (rustc 1.97.1), so the sibling `register_subscription_with_info_sized_inner`
    /// / `..._with_safety_sized_inner`, whose entries really do hold
    /// `[u8; RX_BUF]`, still need `nros::rx_buffer_for!` at the call site.
    pub(crate) fn register_subscription_buffered_on<M, F, const RX_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        qos: QoSProfile,
        callback: F,
        group: Option<&str>,
        rx_bytes: Option<usize>,
    ) -> Result<HandleId, NodeError>
    where
        M: crate::rmw_type_registry::MessageForRmw + 'static,
        F: FnMut(&M) + 'static,
    {
        type Entry<M, F> = SubBufferedEntry<M, F>;

        // RFC-0088 / phase-421 W1 — the message's declared format must be the
        // one the linked backend speaks. Universal: the const lives on
        // `RosMessage`, which `MessageForRmw` requires under every backend.
        crate::format_check::assert_message_format::<M>();
        // Phase 212.K.7.6.b — see `create_publisher_on`.
        crate::rmw_type_registry::register_type::<M>()?;

        // W3b.5 — contracted-endpoint age hook (None = free).
        let age_mon = self.age_lookup::<M>(topic_name);

        // Phase 403 W2 -- one number for the whole allocation. The region size,
        // the strategy's slot size and the pointer arithmetic must agree, so
        // they read the same local rather than each spelling `RX_BUF`.
        //
        // phase-392 W3c -- and `None` no longer means `RX_BUF`, it means DERIVE.
        // This is the one choke point every default registration funnels
        // through, so putting the derivation here is what makes it the default
        // at all four of them (`create_subscription`, `create_subscription_in_group`,
        // the builder's `build()`, and the `/clock` time source) instead of at
        // whichever one a wave happened to touch. An explicit `Some(n)` -- what
        // `.rx_buffer::<N>()` and `.rx_buffer_from_type()` pass -- is still
        // verbatim, so the opt-out and the opt-in both bypass this line.
        let slot_bytes = crate::rmw_type_registry::subscription_slot_bytes::<M>(rx_bytes, RX_BUF);

        let open = self.open_subscription(&SubscriptionRequest {
            node_id: Some(node_id),
            topic_name,
            type_name: <M as RosMessage>::TYPE_NAME,
            type_hash: <M as RosMessage>::TYPE_HASH,
            qos,
            // Phase 392 W3a — the TYPE's bound, not `RX_BUF`. The arena slot
            // size says nothing about the message: a 64-byte type and a 4 KiB
            // type both hinted the same number, so the class was chosen from a
            // value unrelated to what arrives. Falls back to `RX_BUF` for an
            // unbounded type, where no bound exists to state (phase 380).
            backend_hint: Some(crate::rmw_type_registry::subscription_rx_hint::<M>(RX_BUF)),
            slot_bytes,
            // A typed Rust callback takes `&M` and nothing else, so borrowed
            // bytes are enough: deserialize straight from the backend's slot.
            in_place_capable: true,
        })?;
        let SubscriptionOpen {
            slot,
            handle,
            qos,
            in_place,
            slot_bytes,
        } = open;

        // Phase 231 Wave 0.2 (RFC-0038) — in-place dispatch when the backend
        // advertises it: deserialize straight from the borrowed receive slot,
        // no arena buffer (copy #1 removed). Else the buffered path below.
        if in_place {
            let entry_offset = self.arena_alloc::<SubInplaceEntry<M, F>>()?;
            unsafe {
                let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
                let entry_ptr = arena_ptr.add(entry_offset) as *mut SubInplaceEntry<M, F>;
                core::ptr::write(
                    entry_ptr,
                    SubInplaceEntry {
                        handle,
                        callback,
                        age_mon,
                        _phantom: PhantomData,
                    },
                );
            }
            let meta = CallbackMeta {
                offset: entry_offset,
                kind: EntryKind::Subscription,
                arena_len: super::arena::ArenaLen::UNRECORDED,
                try_process: sub_inplace_try_process::<M, F>,
                has_data: sub_inplace_has_data::<M, F>,
                pre_sample: no_pre_sample,
                invocation: InvocationMode::OnNewData,
                drop_fn: drop_entry::<SubInplaceEntry<M, F>>,
            };
            self.emplace_entry(slot, meta, TraceName::Text(topic_name));
            // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
            // SAFETY: a `SubInplaceEntry<M, F>` was written at `entry_offset` just above.
            unsafe {
                self.arm_entry_wake::<SubInplaceEntry<M, F>>(slot, entry_offset, |e, w| {
                    nros_rmw::Subscription::register_waker(&e.handle, w)
                })
            };
            self.apply_node_default_sched(slot, Some(node_id), group);
            return Ok(self.handle_for(slot));
        }

        let (_slot_count, trailing_bytes) = buffered_region_size(qos.depth, slot_bytes);

        let (entry_offset, trailing_offset) =
            self.arena_alloc_with_trailing::<Entry<M, F>>(trailing_bytes)?;

        let buf_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(trailing_offset) };

        let buffer = if qos.depth <= 1 {
            BufferStrategy::Triple(unsafe { TripleBuffer::init(buf_ptr, slot_bytes) })
        } else {
            BufferStrategy::Ring(unsafe { SpscRing::init(buf_ptr, slot_bytes, qos.depth as usize) })
        };

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(entry_offset) as *mut Entry<M, F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    callback,
                    age_mon,
                    _phantom: PhantomData,
                },
            );
        }

        let meta = CallbackMeta {
            offset: entry_offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_try_process::<M, F>,
            has_data: sub_buffered_has_data::<M, F>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<M, F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<M, F>` was written at `entry_offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<M, F>>(slot, entry_offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        // Phase 104.C.4 — apply Node's default SchedContext.
        self.apply_node_default_sched(slot, Some(node_id), group);
        Ok(self.handle_for(slot))
    }

    /// Generic (type-erased) buffered subscription core (the
    /// `node_mut(id).subscription(t).generic(ty, hash)` builder lowers here).
    /// Routes the subscriber creation through the [`NodeId`]'s
    /// session + identity (rclcpp `add_node` pattern).
    ///
    /// Use this in bridge code where two Nodes bind to different RMW
    /// backends:
    ///
    /// ```ignore
    /// let node_in = exec.node_builder("ingress").rmw("zenoh").build()?;
    /// let pub_out = exec.with_node(node_out, |n| {
    ///     n.create_publisher_raw("/fwd", TYPE, HASH)
    /// })??;
    /// exec.register_subscription_buffered_raw_on::<_, 1024>(
    ///     node_in, "/src", TYPE, HASH, qos(), None,
    ///     move |bytes: &[u8]| { let _ = pub_out.publish_serialized(bytes); },
    /// )?;
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_subscription_buffered_raw_on<F, const RX_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        backend_hint: Option<usize>,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8]) + 'static,
    {
        // Issue 0052 — fold the node's baked overrides for this topic before the
        // backend-compat check runs inside `create_subscription`.
        //
        // **This is the one registration that does it**, which phase-456 W8
        // noticed while collapsing the twelve prologues into one and did NOT
        // change: the other eleven reach `create_subscription` with the QoS
        // their caller passed. Whether that is a defect or a deliberate limit
        // of the generic bridge path is a question with a measurable answer and
        // no answer here, so the asymmetry stays where it was, stated.
        let qos = self.fold_node_qos_overrides(node_id, topic_name, qos)?;

        let SubscriptionOpen {
            slot,
            handle,
            qos,
            in_place,
            slot_bytes,
        } = self.open_subscription(&SubscriptionRequest {
            node_id: Some(node_id),
            topic_name,
            type_name,
            type_hash,
            qos,
            // Issue 2208 -- the caller's statement of the type's bound. A
            // type-erased caller that knows the type (the declarative
            // runtime, from its entity metadata) states it; one that does not
            // passes `None`, "stated nothing".
            backend_hint,
            slot_bytes: RX_BUF,
            // Issue 1340 — `FnMut(&[u8])` IS a borrowed-bytes callback, which is
            // exactly what `process_raw_in_place` hands over, so this shape takes
            // the in-place row the way the C raw path does.
            //
            // This used to be `false` because the buffered entry is shared with
            // `Self::add_arena_subscription_callback` and "an in-place twin would
            // have to serve both". It does not: that caller supplies its own
            // subscriber and never reaches `open_subscription`, so no in-place
            // report can arrive there. The branch below is local to this entry
            // point, and the shared buffered emplace is untouched.
            //
            // phase-457 W5 (issue 1522) — spelled as the SHAPE rather than as a
            // literal, because the declarative registrar lowers here and the
            // metadata probe must state the same bool without registering. One
            // definition (`DeclaredSubscriptionShape::in_place_capable`), two
            // readers, so the row the build prices and the claim made here
            // moved together when it flipped.
            in_place_capable: super::declared_shape::DeclaredSubscriptionShape::BufferedRaw
                .in_place_capable(),
        })?;

        if in_place {
            // No receive region: the backend's slot is the buffer for the
            // duration of the callback. This is the whole of issue 1340's saving
            // on the generic path — `buffered_region_size(depth, RX_BUF)` is
            // never reserved.
            type Entry<F> = super::arena::SubInplaceRawEntry<F>;
            let entry_offset = self.arena_alloc::<Entry<F>>()?;
            unsafe {
                let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
                let entry_ptr = arena_ptr.add(entry_offset) as *mut Entry<F>;
                core::ptr::write(entry_ptr, Entry { handle, callback });
            }
            let meta = CallbackMeta {
                offset: entry_offset,
                kind: EntryKind::Subscription,
                arena_len: super::arena::ArenaLen::UNRECORDED,
                try_process: super::arena::sub_inplace_raw_try_process::<F>,
                has_data: super::arena::sub_inplace_raw_has_data::<F>,
                pre_sample: no_pre_sample,
                invocation: InvocationMode::OnNewData,
                drop_fn: drop_entry::<Entry<F>>,
            };
            // Same trace name as the buffered arm, so a trace reads the same
            // whichever dispatch the backend chose.
            self.emplace_entry(slot, meta, TraceName::Slot("sub", slot));
            // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
            // SAFETY: a `Entry<F>` was written at `entry_offset` just above.
            unsafe {
                self.arm_entry_wake::<Entry<F>>(slot, entry_offset, |e, w| {
                    nros_rmw::Subscription::register_waker(&e.handle, w)
                })
            };
        } else {
            self.emplace_raw_buffered_subscription(slot, handle, qos, slot_bytes, callback)?;
        }
        // Phase 104.C.4 — apply Node's default SchedContext.
        self.apply_node_default_sched(slot, Some(node_id), None);
        Ok(self.handle_for(slot))
    }

    /// Register a borrowed (zero-copy) buffered subscription (Phase 229.6,
    /// issue 0007 / RFC-0033 `borrowed` mode).
    ///
    /// `B` is the code-generated borrowed-message marker (e.g. `ImageViewable`)
    /// implementing [`ViewableMessage`](nros_core::ViewableMessage); the
    /// callback receives `&B::View<'a>` — a lifetime-carrying message whose
    /// unbounded sequence/string fields borrow directly from the receive buffer
    /// (no `heapless::Vec` copy). The view is valid only for the callback's
    /// duration.
    ///
    /// **Triple-buffer only.** A borrowed view must reference exactly one
    /// well-defined buffer slot for the callback's duration; an SPSC ring
    /// (`qos.depth > 1`) keeps several samples in flight with no single such
    /// slot. `qos.depth > 1` is therefore rejected with
    /// [`TransportError::Unsupported`].
    pub(crate) fn register_subscription_buffered_borrowed_on<B, F, const RX_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        qos: QoSProfile,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        B: nros_core::ViewableMessage + 'static,
        F: for<'a> FnMut(&B::View<'a>) + 'static,
    {
        type Entry<B, F> = SubBufferedViewEntry<B, F>;

        // Borrowed views require a single well-defined slot (triple buffer).
        if qos.depth > 1 {
            return Err(NodeError::Transport(TransportError::Unsupported));
        }

        let SubscriptionOpen { slot, handle, .. } =
            self.open_subscription(&SubscriptionRequest {
                node_id: Some(node_id),
                topic_name,
                type_name: <B as ViewableMessage>::TYPE_NAME,
                type_hash: <B as ViewableMessage>::TYPE_HASH,
                qos,
                backend_hint: None,
                slot_bytes: RX_BUF,
                // The view borrows the arena's own triple-buffer slot for the
                // callback's duration and `ViewableMessage::deserialize_view` is
                // what produces it, so there is no `FnMut(&[u8])` here to hand a
                // backend slot to. Making this shape in-place is a real option and
                // a separate change: it would move the borrow from the arena to the
                // backend's ring, which is a lifetime argument this item did not
                // make.
                in_place_capable: false,
            })?;

        let (_slot_count, trailing_bytes) = buffered_region_size(qos.depth, RX_BUF);
        let (entry_offset, trailing_offset) =
            self.arena_alloc_with_trailing::<Entry<B, F>>(trailing_bytes)?;
        let buf_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(trailing_offset) };

        // depth <= 1 guaranteed above → always triple buffer.
        let buffer = BufferStrategy::Triple(unsafe { TripleBuffer::init(buf_ptr, RX_BUF) });

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(entry_offset) as *mut Entry<B, F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    callback,
                    _phantom: PhantomData,
                },
            );
        }

        let meta = CallbackMeta {
            offset: entry_offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_view_try_process::<B, F>,
            has_data: sub_buffered_view_has_data::<B, F>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<B, F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<B, F>` was written at `entry_offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<B, F>>(slot, entry_offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, Some(node_id), None);
        Ok(self.handle_for(slot))
    }

    /// Fold node `node_id`'s baked QoS overrides for subscription `topic` into
    /// `qos`: the step the declared subscription paths take before opening
    /// (issue 0052). Shared so the metadata-carrying declared path (issue
    /// 2349) keeps a component's overrides exactly as the plain one does.
    pub(crate) fn fold_node_qos_overrides(
        &self,
        node_id: super::node_record::NodeId,
        topic: &str,
        qos: QoSProfile,
    ) -> Result<QoSProfile, NodeError> {
        let overrides = self
            .nodes
            .get(node_id.index())
            .ok_or(NodeError::InvalidSchedContextBinding)?
            .qos_overrides;
        Ok(super::node_record::apply_qos_override_codes(
            qos,
            topic,
            nros_rmw::QoSOverrideRole::Subscription,
            overrides,
        ))
    }

    /// Register a raw (type-erased) buffered subscription whose callback
    /// also receives a [`RawMessageInfo`](nros_core::RawMessageInfo)
    /// carrying the sample's wire **attachment**.
    ///
    /// Backs the `node.subscription(t).generic(..).message_info().build(cb)`
    /// builder — the cross-RMW bridge reads the bridge_origin tag from
    /// `info.attachment()` for echo suppression. One sample per
    /// `spin_once`; the attachment is staged in a flat per-entry buffer
    /// (cap `RAW_INFO_ATT_CAP`).
    pub fn register_subscription_buffered_raw_info_on<F, const RX_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8], &nros_core::RawMessageInfo) + 'static,
    {
        type Entry<F> = SubBufferedRawInfoEntry<F>;

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id: Some(node_id),
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint: None,
            slot_bytes: RX_BUF,
            // The callback also receives the sample's wire ATTACHMENT, which
            // `process_raw_in_place` does not carry: it hands over borrowed
            // payload bytes and nothing else. Not a limitation of the backend.
            in_place_capable: false,
        })?;

        // Issue 1860 -- in the trailing region, as the C twin. A raw subscription
        // has no type to derive from, so the size is still `RX_BUF`.
        let (offset, trailing) = self.arena_alloc_with_trailing::<Entry<F>>(slot_bytes)?;
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buffer = super::arena::TrailingBuf::init(arena_ptr.add(trailing), slot_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    att: [0u8; super::arena::RAW_INFO_ATT_CAP],
                    callback,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_info_try_process::<F>,
            has_data: sub_buffered_raw_info_has_data::<F>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<F>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<F>>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, Some(node_id), None);
        Ok(self.handle_for(slot))
    }

    /// Register a generic (type-erased) raw subscription
    /// that surfaces E2E [`IntegrityStatus`](nros_rmw::IntegrityStatus) (CRC +
    /// sequence gap/dup) alongside the raw CDR bytes
    /// (`FnMut(&[u8], &IntegrityStatus)`). The type-erased analog of
    /// `register_subscription_with_safety_sized_inner`: the validator lives in
    /// the `RmwSubscriber` (`take_validated`), so the subscriber is created
    /// plainly and no `register_type::<M>()` is needed (the declarative `Node`
    /// path is generic). Used by the declarative runtime's `.safety()` opt-in.
    #[cfg(feature = "safety-e2e")]
    #[allow(clippy::too_many_arguments)]
    pub fn register_subscription_buffered_raw_safety_on<F, const RX_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        backend_hint: Option<usize>,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8], &nros_rmw::IntegrityStatus) + 'static,
    {
        use super::arena::{
            SubBufferedRawSafetyEntry, sub_buffered_raw_safety_has_data,
            sub_buffered_raw_safety_try_process,
        };
        type Entry<F> = SubBufferedRawSafetyEntry<F>;
        let max_age_ms = self.contract_max_age(topic_name);

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id: Some(node_id),
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint, // Issue 2208 -- as the basic raw path.
            slot_bytes: RX_BUF,
            // The sample is taken through `take_validated`, which computes the
            // integrity status as it copies. `process_raw_in_place` has no
            // validating form, so this shape cannot use it.
            //
            // phase-457 W5 (issue 1522) — as the SHAPE, for the reason its
            // sibling in `register_subscription_buffered_raw_on` gives.
            in_place_capable: super::declared_shape::DeclaredSubscriptionShape::BufferedRawSafety
                .in_place_capable(),
        })?;

        // Issue 1860 -- in the trailing region; untyped, so still `RX_BUF` bytes.
        let (offset, trailing) = self.arena_alloc_with_trailing::<Entry<F>>(slot_bytes)?;
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buffer = super::arena::TrailingBuf::init(arena_ptr.add(trailing), slot_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    callback,
                    max_age_ms,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_safety_try_process::<F>,
            has_data: sub_buffered_raw_safety_has_data::<F>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<F>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<F>>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, Some(node_id), None);
        Ok(self.handle_for(slot))
    }

    /// Register a raw byte-shaped callback against a pre-built
    /// `RmwSubscriber` handle.
    ///
    /// Backend-agnostic primitive — the caller is responsible for
    /// obtaining the handle by whatever route the active backend
    /// supports:
    ///
    /// - **Generic ROS-typed flow**: call `Session::create_subscription`
    ///   on `self.session_mut()` with a [`TopicInfo`]. The
    ///   `node_mut(id).subscription(t).generic(ty, hash)` builder is the
    ///   convenience wrapper for this path.
    /// - **Backend-specific flow** (e.g. uORB needs `&'static orb_metadata`):
    ///   reach into the concrete session via [`Self::session_mut`] and
    ///   call its backend-specific create method, then hand the handle
    ///   here. `nros-px4::uorb::create_subscription_with_callback` is
    ///   the example.
    ///
    /// The arena-store + vtable wiring is identical to
    /// `register_subscription_buffered_raw_on`; the only thing that varies is
    /// where the handle came from. Callback fires on every message
    /// delivery during [`spin_once`](Self::spin_once); bytes are
    /// passed as `&[u8]`.
    pub fn add_arena_subscription_callback<F, const RX_BUF: usize>(
        &mut self,
        handle: session::RmwSubscriber,
        qos: QoSProfile,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8]) + 'static,
    {
        let slot = self.next_entry_slot()?;
        self.emplace_raw_buffered_subscription(slot, handle, qos, RX_BUF, callback)?;
        Ok(self.handle_for(slot))
    }

    /// Write a raw buffered subscription entry into an already-claimed slot —
    /// phase-456 W8.
    ///
    /// The shared tail of [`Self::add_arena_subscription_callback`] and
    /// `register_subscription_buffered_raw_on`, which differ only in where the
    /// subscriber came from: one is handed a live `RmwSubscriber`, the other
    /// resolves a topic through [`Self::open_subscription`] and gets one back.
    /// Both then build exactly this entry, and they used to build it twice —
    /// the bridge path by CALLING the other, which meant it claimed a slot,
    /// resolved a topic, and then let the callee claim a second slot it did not
    /// need.
    fn emplace_raw_buffered_subscription<F>(
        &mut self,
        slot: usize,
        handle: session::RmwSubscriber,
        qos: QoSProfile,
        slot_bytes: usize,
        callback: F,
    ) -> Result<(), NodeError>
    where
        F: FnMut(&[u8]) + 'static,
    {
        type Entry<F> = SubBufferedRawEntry<F>;

        let (_slot_count, trailing_bytes) = buffered_region_size(qos.depth, slot_bytes);

        let (entry_offset, trailing_offset) =
            self.arena_alloc_with_trailing::<Entry<F>>(trailing_bytes)?;

        let buf_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(trailing_offset) };

        let buffer = if qos.depth <= 1 {
            BufferStrategy::Triple(unsafe { TripleBuffer::init(buf_ptr, slot_bytes) })
        } else {
            BufferStrategy::Ring(unsafe { SpscRing::init(buf_ptr, slot_bytes, qos.depth as usize) })
        };

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(entry_offset) as *mut Entry<F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    callback,
                },
            );
        }

        let meta = CallbackMeta {
            offset: entry_offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_try_process::<F>,
            has_data: sub_buffered_raw_has_data::<F>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Slot("sub", slot));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<F>` was written at `entry_offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<F>>(slot, entry_offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        Ok(())
    }

    pub(crate) fn register_subscription_with_info_sized_inner<M, F, const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        qos: QoSProfile,
        callback: F,
        // Issue 1860 -- `Some(n)` is a size the caller NAMED (`.rx_buffer::<N>()`),
        // used verbatim; `None` derives it from `M` exactly as the buffered path
        // does, falling back to `RX_BUF` only where `M` states no bound.
        rx_bytes: Option<usize>,
    ) -> Result<HandleId, NodeError>
    where
        M: crate::rmw_type_registry::MessageForRmw + 'static,
        F: FnMut(&M, Option<&nros_core::MessageInfo>) + 'static,
    {
        type Entry<M, F> = SubInfoEntry<M, F>;

        // Phase 212.K.7.6.b — see `create_publisher_on`.
        crate::rmw_type_registry::register_type::<M>()?;

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name: <M as RosMessage>::TYPE_NAME,
            type_hash: <M as RosMessage>::TYPE_HASH,
            qos,
            backend_hint: None,
            slot_bytes: crate::rmw_type_registry::subscription_slot_bytes::<M>(rx_bytes, RX_BUF),
            // The entry's `pre_sample` hook stages a `MessageInfo` beside the
            // payload before the callback runs; an in-place drain has no
            // pre-sample step to hang it on.
            in_place_capable: false,
        })?;

        let (offset, trailing) = self.arena_alloc_with_trailing::<Entry<M, F>>(slot_bytes)?;

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buffer = super::arena::TrailingBuf::init(arena_ptr.add(trailing), slot_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<M, F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    sampled_len: 0,
                    callback,
                    _phantom: PhantomData,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_info_try_process::<M, F>,
            has_data: sub_info_has_data::<M, F>,
            pre_sample: sub_info_pre_sample::<M, F>,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<M, F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<M, F>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<M, F>>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    #[cfg(feature = "safety-e2e")]
    pub(crate) fn register_subscription_with_safety_sized_inner<M, F, const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        qos: QoSProfile,
        callback: F,
        // Issue 1860 -- as `register_subscription_with_info_sized_inner`.
        rx_bytes: Option<usize>,
        // The bound the caller states; `None` falls back to the contract's.
        max_age_ms: Option<u32>,
    ) -> Result<HandleId, NodeError>
    where
        M: crate::rmw_type_registry::MessageForRmw + 'static,
        F: FnMut(&M, &nros_rmw::IntegrityStatus) + 'static,
    {
        type Entry<M, F> = SubSafetyEntry<M, F>;
        let max_age_ms = max_age_ms.or_else(|| self.contract_max_age(topic_name));

        // Phase 212.K.7.6.b — see `create_publisher_on`.
        crate::rmw_type_registry::register_type::<M>()?;

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name: <M as RosMessage>::TYPE_NAME,
            type_hash: <M as RosMessage>::TYPE_HASH,
            qos,
            backend_hint: None,
            slot_bytes: crate::rmw_type_registry::subscription_slot_bytes::<M>(rx_bytes, RX_BUF),
            // Same as the raw safety sibling: the status comes out of
            // `take_validated`, which is a copying take.
            in_place_capable: false,
        })?;

        let (offset, trailing) = self.arena_alloc_with_trailing::<Entry<M, F>>(slot_bytes)?;

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buffer = super::arena::TrailingBuf::init(arena_ptr.add(trailing), slot_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<M, F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    sampled_len: 0,
                    callback,
                    max_age_ms,
                    _phantom: PhantomData,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_safety_try_process::<M, F>,
            has_data: sub_safety_has_data::<M, F>,
            pre_sample: sub_safety_pre_sample::<M, F>,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<M, F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<M, F>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<M, F>>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    /// Register a service callback with the default buffer size.
    ///
    /// The callback is stored in the arena and invoked during [`spin_once()`](Self::spin_once).
    pub fn register_service<Svc, F>(
        &mut self,
        service_name: &str,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        Svc: RosService + 'static,
        Svc::Request: crate::rmw_type_registry::MessageForRmw,
        Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        F: FnMut(&Svc::Request) -> Svc::Reply + 'static,
    {
        self.register_service_sized::<Svc, F, { crate::config::DEFAULT_RX_BUF_SIZE }, { crate::config::DEFAULT_RX_BUF_SIZE }>(service_name, callback)
    }

    /// Register a service callback with custom request/reply buffer sizes.
    pub fn register_service_sized<Svc, F, const REQ_BUF: usize, const REPLY_BUF: usize>(
        &mut self,
        service_name: &str,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        Svc: RosService + 'static,
        Svc::Request: crate::rmw_type_registry::MessageForRmw,
        Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        F: FnMut(&Svc::Request) -> Svc::Reply + 'static,
    {
        type Entry<Svc, F, const RQ: usize, const RP: usize> = SrvEntry<Svc, F, RQ, RP>;

        // Phase 212.K.7.7.b — register both halves of the service round-trip
        // under cyclonedds. No-op for other RMWs. Mirrors the K.7.6.b hook
        // on `Node::create_service_sized`.
        crate::rmw_type_registry::register_type::<Svc::Request>()?;
        crate::rmw_type_registry::register_type::<Svc::Reply>()?;

        let slot = self.next_entry_slot()?;
        // RFC-0128 D8 -- an executor-level service belongs to the primary
        // node, on that node's session, never to the executor's label.
        let (node_name, ns, session_idx) = self.entity_identity(None)?;
        let mut info = ServiceInfo::new(service_name, Svc::SERVICE_NAME, Svc::SERVICE_HASH)
            .with_domain(self.domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            info = info.with_node_name(&node_name);
        }
        let handle = self
            .session_at_mut(session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_service(&info, QoSProfile::services_default())
            .map_err(NodeError::Transport)?;

        let offset = self.arena_alloc::<Entry<Svc, F, REQ_BUF, REPLY_BUF>>()?;

        // SAFETY: same guarantees as register_subscription_sized.
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<Svc, F, REQ_BUF, REPLY_BUF>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    req_buffer: [0u8; REQ_BUF],
                    reply_buffer: [0u8; REPLY_BUF],
                    callback,
                    _phantom: PhantomData,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Service,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: srv_try_process::<Svc, F, REQ_BUF, REPLY_BUF>,
            has_data: srv_has_data::<Svc, F, REQ_BUF, REPLY_BUF>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<Svc, F, REQ_BUF, REPLY_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(service_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<Svc, F, REQ_BUF, REPLY_BUF>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<Svc, F, REQ_BUF, REPLY_BUF>>(slot, offset, |e, w| {
                nros_rmw::ServiceTrait::register_waker(&e.handle, w)
            })
        };
        Ok(self.handle_for(slot))
    }

    /// Node-aware variant of
    /// [`register_service_sized`](Self::register_service_sized).
    pub fn register_service_sized_on<Svc, F, const REQ_BUF: usize, const REPLY_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        service_name: &str,
        qos: QoSProfile,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        Svc: RosService + 'static,
        Svc::Request: crate::rmw_type_registry::MessageForRmw,
        Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        F: FnMut(&Svc::Request) -> Svc::Reply + 'static,
    {
        self.register_service_sized_on_inner::<Svc, F, REQ_BUF, REPLY_BUF>(
            node_id,
            service_name,
            qos,
            callback,
            srv_try_process::<Svc, F, REQ_BUF, REPLY_BUF>,
        )
    }

    /// [`register_service_sized_on`](Self::register_service_sized_on)
    /// for a callback that also receives the request's
    /// [`ServiceInfo`](nros_core::ServiceInfo) — rclrs's `(request, ServiceInfo)`
    /// service callback. A field the backend cannot report arrives as `None`.
    pub fn register_service_with_info_sized_on<
        Svc,
        F,
        const REQ_BUF: usize,
        const REPLY_BUF: usize,
    >(
        &mut self,
        node_id: super::node_record::NodeId,
        service_name: &str,
        qos: QoSProfile,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        Svc: RosService + 'static,
        Svc::Request: crate::rmw_type_registry::MessageForRmw,
        Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        F: FnMut(&Svc::Request, &nros_core::ServiceInfo) -> Svc::Reply + 'static,
    {
        self.register_service_sized_on_inner::<Svc, F, REQ_BUF, REPLY_BUF>(
            node_id,
            service_name,
            qos,
            callback,
            srv_try_process_with_info::<Svc, F, REQ_BUF, REPLY_BUF>,
        )
    }

    /// The one body behind both callback shapes: they share [`SrvEntry`] and
    /// differ only in the dispatch function.
    fn register_service_sized_on_inner<Svc, F, const REQ_BUF: usize, const REPLY_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        service_name: &str,
        qos: QoSProfile,
        callback: F,
        try_process: unsafe fn(*mut u8, u64, u8) -> Result<bool, TransportError>,
    ) -> Result<HandleId, NodeError>
    where
        Svc: RosService + 'static,
        Svc::Request: crate::rmw_type_registry::MessageForRmw,
        Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        F: 'static,
    {
        type Entry<Svc, F, const RQ: usize, const RP: usize> = SrvEntry<Svc, F, RQ, RP>;

        // Phase 212.K.7.7.b — see `register_service_sized`.
        crate::rmw_type_registry::register_type::<Svc::Request>()?;
        crate::rmw_type_registry::register_type::<Svc::Reply>()?;

        let slot = self.next_entry_slot()?;
        let (node_name, ns, session_idx) = {
            let r = self
                .nodes
                .get(node_id.index())
                .ok_or(NodeError::InvalidSchedContextBinding)?;
            (r.name.clone(), r.namespace.clone(), r.session_idx)
        };
        let mut info = ServiceInfo::new(service_name, Svc::SERVICE_NAME, Svc::SERVICE_HASH)
            .with_domain(self.domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            info = info.with_node_name(&node_name);
        }
        let handle = {
            let session = self
                .session_at_mut(session_idx)
                .ok_or(NodeError::BackendMismatch)?;
            // Phase 193.5 — validate against the backend's supported policies
            // (no silent downgrade); request/reply effectively requires RELIABLE.
            super::node::validate_qos_or_report(
                &qos,
                session.supported_qos_policies(),
                "service",
                service_name,
            )?;
            session
                .create_service(&info, qos)
                .map_err(NodeError::Transport)?
        };

        let offset = self.arena_alloc::<Entry<Svc, F, REQ_BUF, REPLY_BUF>>()?;
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<Svc, F, REQ_BUF, REPLY_BUF>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    req_buffer: [0u8; REQ_BUF],
                    reply_buffer: [0u8; REPLY_BUF],
                    callback,
                    _phantom: PhantomData,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Service,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process,
            has_data: srv_has_data::<Svc, F, REQ_BUF, REPLY_BUF>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<Svc, F, REQ_BUF, REPLY_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(service_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry<Svc, F, REQ_BUF, REPLY_BUF>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<Svc, F, REQ_BUF, REPLY_BUF>>(slot, offset, |e, w| {
                nros_rmw::ServiceTrait::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, Some(node_id), None);
        Ok(self.handle_for(slot))
    }

    /// Node-aware variant of
    /// [`register_service`](Self::register_service).
    pub fn register_service_on<Svc, F>(
        &mut self,
        node_id: super::node_record::NodeId,
        service_name: &str,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        Svc: RosService + 'static,
        Svc::Request: crate::rmw_type_registry::MessageForRmw,
        Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        F: FnMut(&Svc::Request) -> Svc::Reply + 'static,
    {
        self.register_service_sized_on::<
            Svc,
            F,
            { crate::config::DEFAULT_RX_BUF_SIZE },
            { crate::config::DEFAULT_RX_BUF_SIZE },
        >(node_id, service_name, QoSProfile::services_default(), callback)
    }

    // ========================================================================
    // Timer registration
    // ========================================================================

    /// The ONE timer registration in the tree (phase-430 W4).
    ///
    /// Every timer verb — the four `Executor::register_timer*` entry points
    /// below, `Node::create_timer_in_group` / `create_timer_on_clock*`, the
    /// declarative `nros::Node` timer, and the C/C++ FFI that lower to them —
    /// constructs its arena entry HERE. Until W4 there were four copies of this
    /// body differing only in `oneshot`, `clock_source` and whether the sched
    /// binding was applied, and phase-425's clock axis reached exactly one of
    /// them; that is how a `nros::main!` component could declare a timer but
    /// not a ROS-time one.
    ///
    /// `node_id` / `group` feed `apply_node_default_sched` (phase 273: group
    /// table > node default > SC 0). `node_id == None` is the legacy unscoped
    /// path and makes that call a no-op.
    pub(crate) fn register_timer_entry<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        period: TimerDuration,
        source: TimerClockSource,
        oneshot: bool,
        group: Option<&str>,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut() + 'static,
    {
        let mut callback = callback;
        self.register_timer_entry_with(
            node_id,
            period,
            source,
            oneshot,
            true,
            group,
            None,
            core::ptr::null_mut(),
            move |_| move |_: &TimerCallInfo| callback(),
        )
    }

    /// [`register_timer_entry`](Self::register_timer_entry), with a CAPTURE
    /// the arena holds — phase-476 W2.
    ///
    /// The callback is BUILT after the allocation, by `make`, from the context
    /// pointer the entry should dispatch with: `place_capture`'s copy of
    /// `capture` when there is one, otherwise `context` unchanged. That is what
    /// lets the capture ride in the timer entry's own trailing region (so a
    /// release frees it) while the closure that reads it is still a plain
    /// `TimerEntry<F>`.
    ///
    /// Issue 1974 — the stored callback takes the dispatcher's
    /// [`TimerCallInfo`]; a plain `FnMut()` is adapted by ignoring it, so there
    /// is one entry type and one dispatch whichever flavour the caller wrote.
    /// `autostart == false` builds the entry CANCELLED (rcl's
    /// `rcl_timer_init2(..., autostart = false)`): it never fires until
    /// [`reset_timer`](Self::reset_timer) starts it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_timer_entry_with<F, M>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        period: TimerDuration,
        source: TimerClockSource,
        oneshot: bool,
        autostart: bool,
        group: Option<&str>,
        capture: Option<&[u8]>,
        context: *mut core::ffi::c_void,
        make: M,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&TimerCallInfo) + 'static,
        M: FnOnce(*mut core::ffi::c_void) -> F,
    {
        // #5778 -- the census hears every timer here, before the table answers,
        // whatever route reached this primitive.
        #[cfg(any(
            feature = "registration-observer",
            all(any(has_rmw, test), feature = "profile-mode")
        ))]
        let slot_seq = next_callback_slot_seq();
        #[cfg(feature = "registration-observer")]
        super::registration_observer::observe_callback_slot(
            super::registration_observer::ObservedCallbackSlot {
                kind: super::registration_observer::CallbackSlotKind::of_timer(
                    source, oneshot, group,
                ),
                period_ms: Some(period.as_millis()),
                seq: slot_seq,
            },
        );
        let slot = self.next_entry_slot()?;
        let capture_len = Self::capture_trailing_len(capture);
        // No capture keeps the exact pre-W2 allocation, so a timer that captures
        // nothing costs what it always did.
        let (offset, context) = if capture_len == 0 {
            (self.arena_alloc::<TimerEntry<F>>()?, context)
        } else {
            let (offset, at) = self.arena_alloc_with_trailing::<TimerEntry<F>>(capture_len)?;
            (offset, self.place_capture(at, capture, context))
        };
        let callback = make(context);

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut TimerEntry<F>;
            core::ptr::write(
                entry_ptr,
                TimerEntry {
                    period_us: period.as_micros(),
                    elapsed_us: 0,
                    overruns: 0,
                    overruns_reported: 0,
                    oneshot,
                    fired: false,
                    cancelled: !autostart,
                    overrun_policy: TimerOverrunPolicy::default(),
                    clock_source: source,
                    // Seeded HERE rather than on the first poll: a zero would
                    // make the first delta the whole epoch, which `Skip` would
                    // then coalesce into one immediate activation and `CatchUp`
                    // into a replay burst of ~10^9 periods. `Steady` reads no
                    // clock at all, so its seed is 0 and is never read.
                    last_clock_ns: source.now_ns(),
                    callback,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Timer,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: timer_try_process::<F>,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            drop_fn: drop_entry::<TimerEntry<F>>,
        };
        self.emplace_entry(slot, meta, TraceName::TimerPeriod(period.as_micros()));
        // The host profile names the row as the census does, so the two join.
        #[cfg(all(any(has_rmw, test), feature = "profile-mode"))]
        super::profile::label_last(&alloc::format!("timer{slot_seq}"));
        // Phase 273 — apply group sched binding (group > node default > SC 0).
        self.apply_node_default_sched(slot, node_id, group);
        Ok(self.handle_for(slot))
    }

    /// Register a repeating timer callback.
    ///
    /// The callback fires every `period` milliseconds during [`spin_once()`](Self::spin_once).
    /// The timer delta is approximated by the `timeout_ms` argument to `spin_once`.
    pub fn register_timer<F>(
        &mut self,
        period: TimerDuration,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_timer_entry(
            None,
            period,
            TimerClockSource::Steady,
            false,
            None,
            callback,
        )
    }

    /// Register a repeating timer driven by a CLOCK rather than by the spin
    /// delta — the shape rclcpp spells
    /// `create_timer(node, clock, period, cb)`.
    ///
    /// [`register_timer`](Self::register_timer) is the wall timer: it consumes
    /// the executor's monotonic spin delta and no simulator can slow it down.
    /// This one reads `source` on every poll and advances by the difference, so
    /// a [`TimerClockSource::Ros`] timer follows `/clock` — it stops while the
    /// simulator is paused, halves with a bag replayed at 0.5x, and restarts
    /// its period on a backwards jump instead of stalling for the length of it.
    ///
    /// With no `/clock` source installed, a `Ros` timer reads system time and
    /// behaves like a wall timer with NTP steps, which is the same fallback
    /// `rclcpp::Clock` has: a node written for simulation still runs standalone.
    ///
    /// The node-level spellings of this are `Node::create_timer_on_clock`
    /// and the declarative `DeclaredNode::create_timer_on_clock`;
    /// all of them reach `register_timer_entry`, which is the only place a
    /// timer entry is built.
    pub fn register_timer_on_clock<F>(
        &mut self,
        period: TimerDuration,
        source: TimerClockSource,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_timer_entry(None, period, source, false, None, callback)
    }

    /// Register a one-shot timer callback.
    ///
    /// The callback fires once after `delay` milliseconds, then becomes inert.
    pub fn register_timer_oneshot<F>(
        &mut self,
        delay: TimerDuration,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_timer_entry(None, delay, TimerClockSource::Steady, true, None, callback)
    }

    /// phase-476 W2 — register a timer whose callback is a C function pointer
    /// and whose CAPTURE the arena holds: the `nros-cpp` road for a C++
    /// lambda, the timer twin of
    /// [`add_arena_subscription_c_callback_with_capture`](Self::add_arena_subscription_c_callback_with_capture).
    ///
    /// `capture`'s bytes are copied into the timer entry's trailing region and
    /// `callback` is called with a pointer to that copy, so the caller keeps
    /// nothing — which is what lets the C++ side hand back a two-word handle
    /// instead of a heap cell the node had to keep alive. Releasing the timer
    /// releases the capture with it.
    ///
    /// `source` picks the clock: [`TimerClockSource::Steady`] is the wall timer
    /// that advances with the spin delta.
    ///
    /// `capture_drop`, when given, is called with the same pointer when the
    /// entry is dropped (released, or the executor torn down), BEFORE its bytes
    /// go back to the arena. A C++ capture is a callable that may own something
    /// (a `std::shared_ptr`, a `std::string`), and its bytes were MOVED here by
    /// copy, so this is the only place its destructor can run.
    pub(crate) fn register_timer_c_capturing(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        period: TimerDuration,
        source: TimerClockSource,
        callback: unsafe extern "C" fn(*mut core::ffi::c_void),
        capture: Option<&[u8]>,
        capture_drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> Result<HandleId, NodeError> {
        self.register_timer_entry_with(
            node_id,
            period,
            source,
            false,
            true,
            None,
            capture,
            core::ptr::null_mut(),
            move |ctx| {
                let held = super::arena::CapturedCallback {
                    callback,
                    guard: super::arena::CaptureGuard {
                        ctx,
                        drop: capture_drop,
                    },
                };
                move |_: &TimerCallInfo| held.call()
            },
        )
    }

    /// [`register_timer_c_capturing`](Self::register_timer_c_capturing) with
    /// the dispatcher's [`TimerCallInfo`] handed to the C callback, a callback
    /// group, and rcl's `autostart` — issue 1974, the road a C++
    /// `TimerInfoCallbackType` lambda and `create_wall_timer(..., autostart)`
    /// take.
    ///
    /// `I` is the FFI's own `#[repr(C)]` mirror of the info struct (the C++
    /// header is generated without includes, so it cannot name this crate's
    /// type); it is built from the executor's `TimerCallInfo` by `From` on each
    /// activation — a copy of two words, never a second computation.
    ///
    /// `autostart == false` registers the timer cancelled; `reset_timer`
    /// starts it. `group` binds it as `register_timer_on` does.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_timer_c_capturing_with_info<I>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        period: TimerDuration,
        source: TimerClockSource,
        autostart: bool,
        group: Option<&str>,
        callback: unsafe extern "C" fn(*const I, *mut core::ffi::c_void),
        capture: Option<&[u8]>,
        capture_drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> Result<HandleId, NodeError>
    where
        I: From<TimerCallInfo> + 'static,
    {
        self.register_timer_entry_with(
            node_id,
            period,
            source,
            false,
            autostart,
            group,
            capture,
            core::ptr::null_mut(),
            move |ctx| {
                let guard = super::arena::CaptureGuard {
                    ctx,
                    drop: capture_drop,
                };
                move |info: &TimerCallInfo| {
                    // Borrow the WHOLE guard: a closure naming only `guard.ctx`
                    // would capture that `Copy` field alone and let the guard
                    // (whose `Drop` runs the capture's destructor) die here.
                    let guard = &guard;
                    let ffi_info = I::from(*info);
                    // SAFETY: the registrant's contract — `callback` reads its
                    // capture through the pointer it is given, and the info
                    // pointer is valid for the duration of the call.
                    unsafe { callback(&ffi_info, guard.ctx) }
                }
            },
        )
    }

    /// Register a repeating timer whose callback receives the dispatcher's
    /// [`TimerCallInfo`] — the Rust counterpart of Jazzy's
    /// `rclcpp::TimerInfoCallbackType` / `rcl_timer_call_info_t`.
    ///
    /// `source` picks the clock both the period and the two call times are
    /// measured on. `autostart == false` creates the timer CANCELLED (rcl's
    /// `rcl_timer_init2(..., autostart)`): it does not fire until
    /// [`reset_timer`](Self::reset_timer) starts it, and its first period
    /// counts from that reset.
    ///
    /// ```ignore
    /// executor.register_timer_with_info(
    ///     TimerDuration::from_millis(10),
    ///     TimerClockSource::Steady,
    ///     true,
    ///     |info| jitter.record(info.lateness_ns()),
    /// )?;
    /// ```
    pub fn register_timer_with_info<F>(
        &mut self,
        period: TimerDuration,
        source: TimerClockSource,
        autostart: bool,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&TimerCallInfo) + 'static,
    {
        self.register_timer_with_info_on(None, period, source, autostart, None, callback)
    }

    /// [`register_timer_with_info`](Self::register_timer_with_info) bound to a
    /// node and an optional callback group — the executor primitive behind
    /// `Node::create_timer_with_info` and the C `rcl_timer_init2` / `rclc_timer_init_default2` /
    /// `rclc_timer_init_with_info` timers. `node_id`/`group` feed
    /// the sched binding exactly as [`register_timer_on`](Self::register_timer_on).
    pub fn register_timer_with_info_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        period: TimerDuration,
        source: TimerClockSource,
        autostart: bool,
        group: Option<&str>,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&TimerCallInfo) + 'static,
    {
        self.register_timer_entry_with(
            node_id,
            period,
            source,
            false,
            autostart,
            group,
            None,
            core::ptr::null_mut(),
            move |_| callback,
        )
    }

    /// Register a repeating timer callback bound to a
    /// specific node and optional callback group. The group name is threaded to
    /// `apply_node_default_sched` so the seeded `group_sched_table` assigns
    /// the timer's callback to the group's `SchedContext`. When `group` is
    /// `None` the node's `default_sched` applies.
    ///
    /// This is the executor-level primitive called by the Rust `_in_group` API
    /// (`Node::create_timer_in_group`) and the C/C++ group-aware timer FFI.
    pub fn register_timer_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        period: TimerDuration,
        callback: F,
        group: Option<&str>,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_timer_entry(
            node_id,
            period,
            TimerClockSource::Steady,
            false,
            group,
            callback,
        )
    }

    // ========================================================================
    // Raw callback registration (for C API)
    // ========================================================================

    /// The kept C-FFI subscription core (Phase 189.M2.b): registers a
    /// raw `RawSubscriptionCallback` fn-ptr + `context` against an
    /// optional node's session. The Rust ergonomic surface is the
    /// `node.subscription(t)` builder (closures); this is the single
    /// primitive the `nros-c` thin wrapper lowers to. `node_id == None`
    /// is the legacy single-node path.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_arena_subscription_c_callback<const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        callback: RawSubscriptionCallback,
        context: *mut core::ffi::c_void,
        group: Option<&str>,
        rx_buffer_hint: usize,
    ) -> Result<HandleId, NodeError> {
        self.add_arena_subscription_c_callback_with_capture::<RX_BUF>(
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            callback,
            context,
            group,
            rx_buffer_hint,
            None,
            None,
        )
    }

    /// The same registration, with the caller's CAPTURE held by the arena —
    /// phase-456 W1.
    ///
    /// `context` is one pointer, which carries a C++ `[this]` capture and not a
    /// `[this, state]` or a `[obj, method]`. When `capture` is `Some`, its
    /// bytes are copied into the arena and `context` is repointed at that copy,
    /// so the caller keeps nothing and nothing the caller owns is referenced
    /// after this returns. When it is `None` the behaviour is exactly the
    /// pre-existing one, which is why the plain entry point above is a wrapper
    /// rather than a second implementation.
    ///
    /// **phase-456 W8 changed two things here.** The capture is a RUNTIME
    /// length — see `Self::place_capture` — so there is no constant the C++
    /// side has to match and no `BufferTooSmall` reachable only by drifting
    /// from it. And this path now reaches the in-place dispatch that the Rust
    /// typed path has had since phase-231: `RawSubscriptionCallback` is
    /// `(const uint8_t*, size_t, void*)`, so the backend's borrowed receive
    /// slot IS the argument, and a C or C++ subscription on zenoh or XRCE
    /// claims no receive region at all.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_arena_subscription_c_callback_with_capture<const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        callback: RawSubscriptionCallback,
        context: *mut core::ffi::c_void,
        group: Option<&str>,
        // phase-402 W2 / issue 0896 — bytes the caller expects to receive; 0 =
        // no opinion. A size-classing backend (zenoh-pico) routes on this, and
        // a subscription that states nothing takes the SMALL class whatever its
        // message type. The C path had no way to say it until the options
        // struct existed.
        rx_buffer_hint: usize,
        capture: Option<&[u8]>,
        // phase-476 W2 — called on the arena's copy of `capture` when the entry
        // is dropped; see `CaptureGuard`. `None` when the capture owns nothing.
        capture_drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> Result<HandleId, NodeError> {
        // phase-403 W3/W5 -- size the arena slot from the TYPE, not from the
        // image-wide default. `rx_buffer_hint` already arrives here (phase-402
        // routed it to the backend's payload class and stopped); spending it on
        // the allocation as well is what makes the buffer per-type.
        //
        // This is the whole saving on the raw path. `RX_BUF` is
        // DEFAULT_RX_BUF_SIZE, so every slot -- publishers and timers included --
        // was charged the largest subscription's buffer. Measured on
        // mr-canhubk344: 36 handles at the correct 2052-byte bound wanted a
        // 242096-byte arena of a 77968-byte region; only 13 of those handles
        // receive anything.
        //
        // 0 keeps the old behaviour, and it means "this CALLER stated nothing"
        // rather than "this type is unbounded" -- an unbounded type is a build
        // error now, so a zero here is a caller that did not ask, never a type
        // that could not answer.
        let slot_bytes = if rx_buffer_hint != 0 {
            rx_buffer_hint
        } else {
            RX_BUF
        };

        let SubscriptionOpen {
            slot,
            handle,
            qos,
            in_place,
            slot_bytes,
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint: Some(rx_buffer_hint),
            slot_bytes,
            // phase-456 W8 — `RawSubscriptionCallback` takes borrowed bytes and
            // a context, which is exactly what `process_raw_in_place` hands it.
            in_place_capable: true,
        })?;

        // The capture is placed AFTER the backend call and BEFORE either entry
        // is written, so both dispatch shapes get the same context and a failed
        // `create_subscription` costs no arena bytes. phase-476 W0 — it rides
        // at the end of the entry's own trailing region, so releasing the entry
        // gives it back.
        let capture_len = Self::capture_trailing_len(capture);

        if in_place {
            let (entry_offset, capture_at) =
                self.arena_alloc_with_trailing::<super::arena::SubInplaceRawCEntry>(capture_len)?;
            let context = self.place_capture(capture_at, capture, context);
            unsafe {
                let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
                let entry_ptr =
                    arena_ptr.add(entry_offset) as *mut super::arena::SubInplaceRawCEntry;
                core::ptr::write(
                    entry_ptr,
                    super::arena::SubInplaceRawCEntry {
                        handle,
                        callback,
                        context,
                        capture: super::arena::CaptureGuard {
                            ctx: context,
                            drop: capture_drop,
                        },
                        age_mon: None,
                    },
                );
            }
            let meta = CallbackMeta {
                offset: entry_offset,
                kind: EntryKind::Subscription,
                arena_len: super::arena::ArenaLen::UNRECORDED,
                try_process: super::arena::sub_inplace_raw_c_try_process,
                has_data: super::arena::sub_inplace_raw_c_has_data,
                pre_sample: no_pre_sample,
                invocation: InvocationMode::OnNewData,
                drop_fn: drop_entry::<super::arena::SubInplaceRawCEntry>,
            };
            self.emplace_entry(slot, meta, TraceName::Text(topic_name));
            // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
            // SAFETY: a `super::arena::SubInplaceRawCEntry` was written at `entry_offset` just above.
            unsafe {
                self.arm_entry_wake::<super::arena::SubInplaceRawCEntry>(
                    slot,
                    entry_offset,
                    |e, w| nros_rmw::Subscription::register_waker(&e.handle, w),
                )
            };
            self.apply_node_default_sched(slot, node_id, group);
            return Ok(self.handle_for(slot));
        }

        let (_slot_count, trailing_bytes) = buffered_region_size(qos.depth, slot_bytes);

        // The ring first, then the capture on the next `u64` boundary after it.
        let ring_len = trailing_bytes.next_multiple_of(core::mem::align_of::<u64>());
        let (entry_offset, trailing_offset) =
            self.arena_alloc_with_trailing::<SubBufferedRawCEntry>(ring_len + capture_len)?;
        let context = self.place_capture(trailing_offset + ring_len, capture, context);

        let buf_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(trailing_offset) };

        let buffer = if qos.depth <= 1 {
            BufferStrategy::Triple(unsafe { TripleBuffer::init(buf_ptr, slot_bytes) })
        } else {
            BufferStrategy::Ring(unsafe { SpscRing::init(buf_ptr, slot_bytes, qos.depth as usize) })
        };

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(entry_offset) as *mut SubBufferedRawCEntry;
            core::ptr::write(
                entry_ptr,
                SubBufferedRawCEntry {
                    handle,
                    buffer,
                    callback,
                    context,
                    capture: super::arena::CaptureGuard {
                        ctx: context,
                        drop: capture_drop,
                    },
                    age_mon: None,
                },
            );
        }

        let meta = CallbackMeta {
            offset: entry_offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_c_try_process,
            has_data: sub_buffered_raw_c_has_data,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<SubBufferedRawCEntry>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `SubBufferedRawCEntry` was written at `entry_offset` just above.
        unsafe {
            self.arm_entry_wake::<SubBufferedRawCEntry>(slot, entry_offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, group);
        Ok(self.handle_for(slot))
    }

    /// phase-417 W5.a (RFC-0089 stage 5) — the TYPED C-FFI subscription core:
    /// the same registration as [`Self::add_arena_subscription_c_callback`],
    /// plus caller-owned message storage and the erased deserialiser for its
    /// type, so the callback receives a DESERIALISED message instead of CDR
    /// bytes.
    ///
    /// This is the Rust half of rclc's
    /// `rclc_executor_add_subscription(executor, subscription, msg, callback,
    /// invocation)`. rclc has no allocator on that path either — it makes the
    /// CALLER own the storage, which is exactly what `msg` is here. The C
    /// ledger recorded our byte-oriented delivery as forced by "no allocator";
    /// the compared surface operates under the same constraint, so the reason
    /// was false and the divergence was avoidable (issue 1022 / W-C3).
    ///
    /// The raw path is untouched and stays: a byte-oriented subscriber is a
    /// legitimate thing to want, and this is additive.
    ///
    /// # Contract on failure
    /// If `deserialize` returns non-zero the callback is **not** invoked, the
    /// sample is dropped, `try_process` reports
    /// `TransportError::DeserializationError` (so it lands in
    /// `SpinOnceResult::subscription_errors`), and a rate-limited `nros_log`
    /// error names the length and the return code. A message that does not fit
    /// the caller's storage arrives here as exactly that failure: both the
    /// bounded-string and bounded-sequence decoders refuse rather than
    /// truncate, so there is no silent short read.
    ///
    /// # Safety
    /// `msg` must point to storage of the type `deserialize` writes, valid for
    /// as long as the subscription is registered. Nothing here drops it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn add_arena_subscription_c_typed_callback<const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        msg: core::ptr::NonNull<core::ffi::c_void>,
        deserialize: RawMessageDeserializeFn,
        callback: TypedSubscriptionCallback,
        context: *mut core::ffi::c_void,
        group: Option<&str>,
        // Same meaning as on the raw path: bytes the caller expects to receive,
        // 0 = no opinion. A typed caller normally HAS an answer — the generated
        // `<Msg>_RX_MAX_SERIALIZED_SIZE` — which is why the C entry point takes
        // it rather than defaulting.
        rx_buffer_hint: usize,
    ) -> Result<HandleId, NodeError> {
        let SubscriptionOpen {
            slot,
            handle,
            qos,
            slot_bytes: rx_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint: Some(rx_buffer_hint),
            // phase-403 W3/W5, unchanged: the hint sizes the arena slot, and 0
            // means "this caller stated nothing", never "this type is zero
            // bytes".
            slot_bytes: if rx_buffer_hint != 0 {
                rx_buffer_hint
            } else {
                RX_BUF
            },
            // The callback receives the caller's DESERIALISED storage, written
            // by `deserialize` from the sample's bytes, so borrowed bytes would
            // be enough and this shape could take the in-place row. It does not
            // yet: `SubBufferedTypedCEntry` also owns the `msg` pointer and the
            // deserialiser, so an in-place twin is a second entry type rather
            // than a flag, and phase-456 W8's acceptance is the RAW C path.
            // Stated here rather than left blank because a `false` nobody wrote
            // down is what this whole item is about.
            in_place_capable: false,
        })?;

        let (_slot_count, trailing_bytes) = buffered_region_size(qos.depth, rx_bytes);

        let (entry_offset, trailing_offset) =
            self.arena_alloc_with_trailing::<SubBufferedTypedCEntry>(trailing_bytes)?;

        let buf_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(trailing_offset) };

        let buffer = if qos.depth <= 1 {
            BufferStrategy::Triple(unsafe { TripleBuffer::init(buf_ptr, rx_bytes) })
        } else {
            BufferStrategy::Ring(unsafe { SpscRing::init(buf_ptr, rx_bytes, qos.depth as usize) })
        };

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(entry_offset) as *mut SubBufferedTypedCEntry;
            core::ptr::write(
                entry_ptr,
                SubBufferedTypedCEntry {
                    handle,
                    buffer,
                    msg: msg.as_ptr(),
                    deserialize,
                    callback,
                    context,
                },
            );
        }

        let meta = CallbackMeta {
            offset: entry_offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_typed_c_try_process,
            has_data: sub_buffered_typed_c_has_data,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<SubBufferedTypedCEntry>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `SubBufferedTypedCEntry` was written at `entry_offset` just above.
        unsafe {
            self.arm_entry_wake::<SubBufferedTypedCEntry>(slot, entry_offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, group);
        Ok(self.handle_for(slot))
    }

    /// Register a raw subscription whose closure receives each
    /// sample's [`MessageInfo`](nros_core::MessageInfo) (`None` from a backend
    /// that reports none): the raw twin of the typed `with_info` path, for a
    /// caller that deserializes itself. Backs the C++
    /// `(const M&, const rclcpp::MessageInfo&)` subscription callback
    /// (`nros_cpp_subscription_register_message_info`).
    ///
    /// `rx_buffer_hint` sizes both the backend's payload class and the arena
    /// slot, as on [`add_arena_subscription_c_info_callback`](crate::executor::ffi::ExecutorFfi::add_arena_subscription_c_info_callback);
    /// 0 falls back to `DEFAULT_RX_BUF_SIZE`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_arena_subscription_msg_info_closure<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        rx_buffer_hint: usize,
        callback: F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8], Option<&nros_core::MessageInfo>) + 'static,
    {
        self.register_subscription_buffered_raw_msg_info_on(
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            rx_buffer_hint,
            core::ptr::null_mut(),
            None,
            move |_| callback,
        )
    }

    // Issue 2717.
    /// The same registration with the caller's CAPTURE held by the arena:
    /// the metadata twin of
    /// `add_arena_subscription_c_callback_with_capture` (the plain C path).
    /// `capture`'s bytes are copied into the entry's region; `make` builds the
    /// callback from the context pointer it is to dispatch with (the arena
    /// copy, or `context` when there is none) and owns whatever releases the
    /// capture, so dropping the entry runs it once. Backs C++'s freestanding
    /// `(const M&, const rclcpp::MessageInfo&)` callback, which has no heap to
    /// own its callable.
    #[allow(clippy::too_many_arguments)]
    pub fn add_arena_subscription_msg_info_closure_with_capture<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        rx_buffer_hint: usize,
        context: *mut core::ffi::c_void,
        capture: Option<&[u8]>,
        make: impl FnOnce(*mut core::ffi::c_void) -> F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8], Option<&nros_core::MessageInfo>) + 'static,
    {
        self.register_subscription_buffered_raw_msg_info_on(
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            rx_buffer_hint,
            context,
            capture,
            make,
        )
    }

    /// The one body behind
    /// [`add_arena_subscription_msg_info_closure`](Self::add_arena_subscription_msg_info_closure)
    /// (C++'s `(const M&, const rclcpp::MessageInfo&)` callback) and the
    /// declarative runtime's lowering for a component subscription that asked
    /// for `CallbackCtx::message_info` (issue 2349,
    /// `DeclaredSubscriptionShape::BufferedRawInfo`). One path, so the
    /// metadata a component reads is the metadata a C++ callback reads.
    ///
    /// `capture` (issue 2717) is the caller's callback CAPTURE, held by the
    /// arena as the plain C path holds it
    /// ([`add_arena_subscription_c_callback_with_capture`](Self::add_arena_subscription_c_callback_with_capture)):
    /// its bytes are copied to the entry's trailing region after the receive
    /// buffer, so releasing the entry gives them back and the caller keeps
    /// nothing. `make` builds the callback from the context pointer it is to
    /// dispatch with: the arena copy, or `context` when there is no capture.
    /// This is what lets a freestanding C++ build, with no allocator, register
    /// a metadata callback.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_subscription_buffered_raw_msg_info_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        rx_buffer_hint: usize,
        context: *mut core::ffi::c_void,
        capture: Option<&[u8]>,
        make: impl FnOnce(*mut core::ffi::c_void) -> F,
    ) -> Result<HandleId, NodeError>
    where
        F: FnMut(&[u8], Option<&nros_core::MessageInfo>) + 'static,
    {
        type Entry<F> = SubBufferedRawMsgInfoEntry<F>;

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes: rx_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint: Some(rx_buffer_hint),
            slot_bytes: if rx_buffer_hint != 0 {
                rx_buffer_hint
            } else {
                crate::config::DEFAULT_RX_BUF_SIZE
            },
            // The metadata comes with a COPYING take (`take_serialized_with_info`),
            // so this shape cannot dispatch in place. Spelled as the SHAPE, which
            // the metadata probe states without registering (issue 2349).
            in_place_capable: super::declared_shape::DeclaredSubscriptionShape::BufferedRawInfo
                .in_place_capable(),
        })?;

        // The receive buffer first, then the capture on the next `u64`
        // boundary after it, as the plain C path lays out its ring.
        let capture_len = Self::capture_trailing_len(capture);
        let buf_len = rx_bytes.next_multiple_of(core::mem::align_of::<u64>());
        let (offset, trailing_offset) =
            self.arena_alloc_with_trailing::<Entry<F>>(buf_len + capture_len)?;
        let context = self.place_capture(trailing_offset + buf_len, capture, context);
        let callback = make(context);
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buffer = super::arena::TrailingBuf::init(arena_ptr.add(trailing_offset), rx_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<F>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer,
                    callback,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_msg_info_try_process::<F>,
            has_data: sub_buffered_raw_msg_info_has_data::<F>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry<F>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // SAFETY: an `Entry<F>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry<F>>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    /// Phase 189.M3.4 — register a raw C-fn-ptr subscription whose callback
    /// also receives the sample's wire **attachment**
    /// ([`RawSubscriptionInfoCallback`]: `(data, len, attachment, att_len,
    /// context)`) — the C analog of the Rust
    /// `node.subscription(t).generic(..).message_info()` builder. Backs the C
    /// FFI `rclc_executor_add_subscription_raw_with_info`. Flat per-entry
    /// payload + attachment buffers (cap `RAW_INFO_ATT_CAP`);
    /// one sample per `spin_once`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_arena_subscription_c_info_callback<const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        callback: RawSubscriptionInfoCallback,
        context: *mut core::ffi::c_void,
        // phase-408 W5a/W5b — bytes the caller expects to receive; 0 = no
        // opinion. It now buys BOTH halves: the BACKEND's payload size-class
        // routing (W5a, below) and the ARENA slot (W5b, further down). `RX_BUF`
        // survives only as the fallback for a caller that states nothing, which
        // is exactly its role on the plain C path.
        rx_buffer_hint: usize,
    ) -> Result<HandleId, NodeError> {
        type Entry = SubBufferedRawInfoCEntry;

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes: rx_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint: Some(rx_buffer_hint),
            // phase-408 W5b — the hint sizes the ARENA too, not just the
            // backend's size class. 0 still means "this caller stated nothing",
            // so `RX_BUF` -- `DEFAULT_RX_BUF_SIZE` at every call site -- is what
            // it falls back to, and an unhinted registration claims the same
            // bytes it always did.
            slot_bytes: if rx_buffer_hint != 0 {
                rx_buffer_hint
            } else {
                RX_BUF
            },
            // Carries the wire attachment — see the Rust `_raw_info_on` twin.
            in_place_capable: false,
        })?;

        let (offset, trailing_offset) = self.arena_alloc_with_trailing::<Entry>(rx_bytes)?;
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buf = super::arena::TrailingBuf::init(arena_ptr.add(trailing_offset), rx_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer: buf,
                    att: [0u8; super::arena::RAW_INFO_ATT_CAP],
                    callback,
                    context,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_info_c_try_process,
            has_data: sub_buffered_raw_info_c_has_data,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    /// Phase 269 W3 — register a raw C-fn-ptr subscription whose callback
    /// ALSO surfaces the sample's E2E integrity status (CRC + sequence gap/dup)
    /// alongside the CDR bytes — the C/C++ component-callback analog of Rust's
    /// `register_subscription_buffered_raw_safety_on` (`FnMut(&[u8], &IntegrityStatus)`).
    ///
    /// The executor validates the sample via `take_validated` and unpacks the
    /// [`nros_rmw::IntegrityStatus`] into plain scalars (gap, duplicate,
    /// crc_valid, and `publisher_changed`, `age_ms` and `stale` for the
    /// [`SafetyCallbackC::Full`](super::types::SafetyCallbackC) shape)
    /// before calling `callback`. This avoids introducing a
    /// cbindgen-visible struct at the executor layer; the C/C++ headers pack them
    /// back into their local integrity-status typedef.
    ///
    /// Requires the `safety-e2e` feature. Backed by `SubBufferedRawSafetyCEntry`.
    #[cfg(feature = "safety-e2e")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_arena_subscription_c_validated_callback<const RX_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        topic_name: &str,
        type_name: &str,
        type_hash: &str,
        qos: QoSProfile,
        callback: super::types::SafetyCallbackC,
        context: *mut core::ffi::c_void,
        // phase-408 W5a/W5b — bytes the caller expects to receive; 0 = no
        // opinion. It now buys BOTH halves: the BACKEND's payload size-class
        // routing (W5a, below) and the ARENA slot (W5b, further down). `RX_BUF`
        // survives only as the fallback for a caller that states nothing, which
        // is exactly its role on the plain C path.
        rx_buffer_hint: usize,
        // The oldest sample this subscription accepts, in milliseconds. `None`
        // = the topic's contract `max_age`, if it has one; a stated bound wins.
        max_age_ms: Option<u32>,
    ) -> Result<HandleId, NodeError> {
        use super::arena::{
            SubBufferedRawSafetyCEntry, TrailingBuf, sub_buffered_raw_safety_c_has_data,
            sub_buffered_raw_safety_c_try_process,
        };
        type Entry = SubBufferedRawSafetyCEntry;
        let max_age_ms = max_age_ms.or_else(|| self.contract_max_age(topic_name));

        let SubscriptionOpen {
            slot,
            handle,
            slot_bytes: rx_bytes,
            ..
        } = self.open_subscription(&SubscriptionRequest {
            node_id,
            topic_name,
            type_name,
            type_hash,
            qos,
            backend_hint: Some(rx_buffer_hint),
            // phase-408 W5b — same as the info sibling: one flat slot in the
            // trailing region, sized from the hint, `RX_BUF` only as the
            // stated-nothing fallback.
            slot_bytes: if rx_buffer_hint != 0 {
                rx_buffer_hint
            } else {
                RX_BUF
            },
            // Carries the integrity status, which comes from `take_validated`.
            in_place_capable: false,
        })?;

        let (offset, trailing_offset) = self.arena_alloc_with_trailing::<Entry>(rx_bytes)?;
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let buf = TrailingBuf::init(arena_ptr.add(trailing_offset), rx_bytes);
            let entry_ptr = arena_ptr.add(offset) as *mut Entry;
            core::ptr::write(
                entry_ptr,
                Entry {
                    handle,
                    buffer: buf,
                    callback,
                    context,
                    max_age_ms,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Subscription,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: sub_buffered_raw_safety_c_try_process,
            has_data: sub_buffered_raw_safety_c_has_data,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<Entry>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(topic_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `Entry` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<Entry>(slot, offset, |e, w| {
                nros_rmw::Subscription::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    /// Register a raw (untyped) service callback.
    ///
    /// Register a raw (untyped) service callback with the default buffer size.
    ///
    /// The callback receives and produces CDR bytes without typed
    /// deserialization/serialization. Used by the C API wrapper.
    pub(crate) fn register_service_raw(
        &mut self,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        callback: RawServiceCallback,
        context: *mut core::ffi::c_void,
    ) -> Result<HandleId, NodeError> {
        self.register_service_raw_sized::<{ crate::config::DEFAULT_RX_BUF_SIZE }, { crate::config::DEFAULT_RX_BUF_SIZE }>(
            service_name,
            service_type,
            service_hash,
            QoSProfile::services_default(),
            callback,
            context,
        )
    }

    /// Register a raw (untyped) service callback with custom buffer sizes + QoS.
    ///
    /// `REQ_BUF` and `REPLY_BUF` set the stack-allocated CDR buffers
    /// for the request and reply respectively. Increase for services
    /// with large payloads (e.g., parameter services). `qos` applies to both
    /// the request + reply endpoints (Phase 193.2c).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_raw_sized<const REQ_BUF: usize, const REPLY_BUF: usize>(
        &mut self,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: RawServiceCallback,
        context: *mut core::ffi::c_void,
    ) -> Result<HandleId, NodeError> {
        self.register_service_raw_sized_inner::<REQ_BUF, REPLY_BUF, RawServiceCallback>(
            None,
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            context,
            None,
            None,
        )
    }

    /// Phase 104.C.3.3.a — Node-aware variant of
    /// [`Self::register_service_raw_sized`]. C-FFI path.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_raw_sized_on<const REQ_BUF: usize, const REPLY_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: RawServiceCallback,
        context: *mut core::ffi::c_void,
    ) -> Result<HandleId, NodeError> {
        self.register_service_raw_sized_inner::<REQ_BUF, REPLY_BUF, RawServiceCallback>(
            Some(node_id),
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            context,
            None,
            None,
        )
    }

    /// phase-488 — [`Self::register_service_raw_sized`] / `_on` with the
    /// handler's CAPTURE copied into the entry's own region, as
    /// [`Self::add_arena_subscription_c_callback_with_capture`] does for a
    /// subscription. The dispatch context becomes the arena's copy, and
    /// `capture_drop` (when given) destroys it with the entry. This is what lets a
    /// C++ service handler carry state (`std::bind(&Node::on_x, this, _1, _2)`,
    /// a capturing lambda): a context word holds a `[this]` and not a
    /// pointer-to-member plus its object.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_raw_capturing<const REQ_BUF: usize, const REPLY_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: RawServiceCallback,
        capture: Option<&[u8]>,
        capture_drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> Result<HandleId, NodeError> {
        self.register_service_raw_sized_inner::<REQ_BUF, REPLY_BUF, RawServiceCallback>(
            node_id,
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            core::ptr::null_mut(),
            capture,
            capture_drop,
        )
    }

    /// A raw service whose callback also receives the request's
    /// id (client writer GUID + client sequence number), rclc's
    /// `rclc_service_callback_with_request_id_t` shape in CDR bytes. The id is
    /// the one the backend reported for the request being dispatched
    /// ([`ServiceTrait::request_info`](nros_rmw::ServiceTrait::request_info)),
    /// all zeros when it reported none.
    ///
    /// One entry point for every registration shape: `node_id` as
    /// `register_service_raw_sized_on` (or `None`), and `capture` as
    /// `register_service_raw_capturing` (or `None`, with `context`
    /// passed through instead).
    #[allow(clippy::too_many_arguments)]
    pub fn register_service_raw_with_request_id_sized<
        const REQ_BUF: usize,
        const REPLY_BUF: usize,
    >(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: RawServiceRequestIdCallback,
        context: *mut core::ffi::c_void,
        capture: Option<&[u8]>,
        capture_drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> Result<HandleId, NodeError> {
        self.register_service_raw_sized_inner::<REQ_BUF, REPLY_BUF, RawServiceRequestIdCallback>(
            node_id,
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            context,
            capture,
            capture_drop,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_service_raw_sized_inner<
        const REQ_BUF: usize,
        const REPLY_BUF: usize,
        C: super::arena::RawServiceDispatch,
    >(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: C,
        context: *mut core::ffi::c_void,
        capture: Option<&[u8]>,
        capture_drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> Result<HandleId, NodeError> {
        let slot = self.next_entry_slot()?;
        let (node_name, ns, session_idx) = self.entity_identity(node_id)?;
        let mut info = ServiceInfo::new(service_name, service_type, service_hash)
            .with_domain(self.domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            info = info.with_node_name(&node_name);
        }
        let handle = {
            let session = self
                .session_at_mut(session_idx)
                .ok_or(NodeError::BackendMismatch)?;
            // Phase 193.5 — validate against the backend's supported policies
            // (no silent downgrade); request/reply effectively requires RELIABLE.
            super::node::validate_qos_or_report(
                &qos,
                session.supported_qos_policies(),
                "service",
                service_name,
            )?;
            session
                .create_service(&info, qos)
                .map_err(NodeError::Transport)?
        };

        // phase-488 — a capture rides at the end of the entry's own region, as
        // a subscription's does, so releasing the entry gives it back. No
        // capture keeps `arena_alloc`, so a C caller's arena use does not move.
        let capture_len = Self::capture_trailing_len(capture);
        let (offset, context) = if capture_len == 0 {
            (
                self.arena_alloc::<SrvRawEntry<REQ_BUF, REPLY_BUF, C>>()?,
                context,
            )
        } else {
            let (offset, capture_at) =
                self.arena_alloc_with_trailing::<SrvRawEntry<REQ_BUF, REPLY_BUF, C>>(capture_len)?;
            (offset, self.place_capture(capture_at, capture, context))
        };

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut SrvRawEntry<REQ_BUF, REPLY_BUF, C>;
            core::ptr::write(
                entry_ptr,
                SrvRawEntry {
                    handle,
                    req_buffer: [0u8; REQ_BUF],
                    reply_buffer: [0u8; REPLY_BUF],
                    callback,
                    context,
                    capture: super::arena::CaptureGuard {
                        ctx: context,
                        drop: capture_drop,
                    },
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::Service,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: srv_raw_try_process::<REQ_BUF, REPLY_BUF, C>,
            has_data: srv_raw_has_data::<REQ_BUF, REPLY_BUF, C>,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drop_entry::<SrvRawEntry<REQ_BUF, REPLY_BUF, C>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(service_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `SrvRawEntry<REQ_BUF, REPLY_BUF, C>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<SrvRawEntry<REQ_BUF, REPLY_BUF, C>>(slot, offset, |e, w| {
                nros_rmw::ServiceTrait::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    // ========================================================================
    // Raw service client registration (Phase 82)
    // ========================================================================

    /// Register a raw (untyped) service client with the default reply
    /// buffer size.
    ///
    /// The client is owned by the executor's arena. Each `spin_once`
    /// dispatch polls the in-flight reply slot via `take_response_raw`
    /// and fires the registered callback when the response arrives.
    /// Used by the C API thin wrapper — see Phase 82.
    pub(crate) fn register_service_client_raw(
        &mut self,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        callback: Option<RawResponseCallback>,
        context: *mut core::ffi::c_void,
    ) -> Result<HandleId, NodeError> {
        self.register_service_client_raw_sized::<{ crate::config::DEFAULT_RX_BUF_SIZE }>(
            service_name,
            service_type,
            service_hash,
            QoSProfile::services_default(),
            callback,
            context,
        )
    }

    /// Register a raw service client with a custom reply buffer size + QoS.
    ///
    /// `qos` applies to the client's request + reply endpoints (Phase 193.3b);
    /// defaults to [`QoSProfile::services_default`] via the convenience
    /// wrapper.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_client_raw_sized<const REPLY_BUF: usize>(
        &mut self,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: Option<RawResponseCallback>,
        context: *mut core::ffi::c_void,
    ) -> Result<HandleId, NodeError> {
        self.register_service_client_raw_sized_inner::<REPLY_BUF>(
            None,
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            context,
            None,
        )
    }

    /// Phase 104.C.3.3.a — Node-aware variant of
    /// [`Self::register_service_client_raw_sized`]. Routes the client
    /// creation through the named Node's session.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_client_raw_sized_on<const REPLY_BUF: usize>(
        &mut self,
        node_id: super::node_record::NodeId,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: Option<RawResponseCallback>,
        context: *mut core::ffi::c_void,
    ) -> Result<HandleId, NodeError> {
        self.register_service_client_raw_sized_inner::<REPLY_BUF>(
            Some(node_id),
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            context,
            None,
        )
    }

    /// phase-515 C3 — a raw service client whose response callback reads a
    /// CAPTURE the arena holds, the client twin of
    /// [`register_service_raw_capturing`](Self::register_service_raw_capturing).
    ///
    /// rclc's typed `rclc_executor_add_client(executor, client, response_msg,
    /// callback)` needs three words at dispatch — the caller's response
    /// storage, the type's deserialiser and the callback — and the raw entry
    /// has one context word. The capture is copied to the end of the entry's
    /// own region and `callback` is handed a pointer to that copy, so the C
    /// side keeps nothing and releasing the client releases the capture.
    /// `rclc_client_call` swaps its own one-shot pair in and out of the entry
    /// and restores this one, so a typed client can still be called
    /// synchronously.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_client_raw_capturing<const REPLY_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: Option<RawResponseCallback>,
        capture: Option<&[u8]>,
    ) -> Result<HandleId, NodeError> {
        self.register_service_client_raw_sized_inner::<REPLY_BUF>(
            node_id,
            service_name,
            service_type,
            service_hash,
            qos,
            callback,
            core::ptr::null_mut(),
            capture,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_service_client_raw_sized_inner<const REPLY_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: Option<RawResponseCallback>,
        context: *mut core::ffi::c_void,
        capture: Option<&[u8]>,
    ) -> Result<HandleId, NodeError> {
        let slot = self.next_entry_slot()?;
        let (node_name, ns, session_idx) = self.entity_identity(node_id)?;
        let mut info = ServiceInfo::new(service_name, service_type, service_hash)
            .with_domain(self.domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            info = info.with_node_name(&node_name);
        }
        let handle = {
            let session = self
                .session_at_mut(session_idx)
                .ok_or(NodeError::BackendMismatch)?;
            // Phase 193.5 — validate against the backend's supported policies
            // (no silent downgrade); request/reply effectively requires RELIABLE.
            super::node::validate_qos_or_report(
                &qos,
                session.supported_qos_policies(),
                "client",
                service_name,
            )?;
            session.create_client(&info, qos).map_err(|e| {
                super::node::creation_refused(
                    "service client",
                    info.name,
                    e,
                    TransportError::ServiceClientCreationFailed,
                )
            })?
        };

        // phase-515 C3 — a capture rides at the end of the entry's own region,
        // as a service's does (phase-488). No capture keeps `arena_alloc`, so a
        // client registered without one uses exactly the arena it always did.
        let capture_len = Self::capture_trailing_len(capture);
        let (offset, context) = if capture_len == 0 {
            (
                self.arena_alloc::<ServiceClientRawArenaEntry<REPLY_BUF>>()?,
                context,
            )
        } else {
            let (offset, capture_at) = self
                .arena_alloc_with_trailing::<ServiceClientRawArenaEntry<REPLY_BUF>>(capture_len)?;
            (offset, self.place_capture(capture_at, capture, context))
        };
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut ServiceClientRawArenaEntry<REPLY_BUF>;
            core::ptr::write(
                entry_ptr,
                ServiceClientRawArenaEntry {
                    handle,
                    reply_buffer: [0u8; REPLY_BUF],
                    pending: false,
                    reply_ready: core::sync::atomic::AtomicBool::new(false),
                    callback,
                    request_id_callback: None,
                    context,
                    sequences: super::arena::ClientSequences::new(),
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ServiceClient,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: service_client_raw_try_process::<REPLY_BUF>,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            drop_fn: drop_entry::<ServiceClientRawArenaEntry<REPLY_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(service_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `ServiceClientRawArenaEntry<REPLY_BUF>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<ServiceClientRawArenaEntry<REPLY_BUF>>(slot, offset, |e, w| {
                nros_rmw::ClientTrait::register_waker(&e.handle, w)
            })
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok(self.handle_for(slot))
    }

    /// RFC-0041 / Phase 239.1 — register a **typed callback** service client.
    /// The reply is eager-drained at `spin_once` and dispatched to `callback` as
    /// a deserialized `Svc::Reply`. Returns the scheduling [`HandleId`] and a
    /// `*mut` to the arena entry's send header (used to build the typed
    /// [`ServiceClientCallback`](super::handles::ServiceClientCallback)).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_service_client_callback<Svc, F, const REPLY_BUF: usize>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        service_name: &str,
        service_type: &str,
        service_hash: &str,
        qos: QoSProfile,
        callback: F,
    ) -> Result<(HandleId, *mut ServiceClientSendHeader<REPLY_BUF>), NodeError>
    where
        Svc: nros_core::RosService + 'static,
        // Issue 2148 — `ReplyOnly(closure)` or `ReplyWithInfo(closure)`.
        F: super::arena::ClientReplyCallback<Svc::Reply> + 'static,
    {
        let slot = self.next_entry_slot()?;
        let (node_name, ns, session_idx) = self.entity_identity(node_id)?;
        let mut info = ServiceInfo::new(service_name, service_type, service_hash)
            .with_domain(self.domain_id)
            .with_namespace(&ns);
        if !node_name.is_empty() {
            info = info.with_node_name(&node_name);
        }
        let handle = {
            let session = self
                .session_at_mut(session_idx)
                .ok_or(NodeError::BackendMismatch)?;
            super::node::validate_qos_or_report(
                &qos,
                session.supported_qos_policies(),
                "client",
                service_name,
            )?;
            session.create_client(&info, qos).map_err(|e| {
                super::node::creation_refused(
                    "service client",
                    info.name,
                    e,
                    TransportError::ServiceClientCreationFailed,
                )
            })?
        };

        let offset = self.arena_alloc::<ServiceClientCallbackEntry<Svc, F, REPLY_BUF>>()?;
        let hdr_ptr = unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr =
                arena_ptr.add(offset) as *mut ServiceClientCallbackEntry<Svc, F, REPLY_BUF>;
            core::ptr::write(
                entry_ptr,
                ServiceClientCallbackEntry {
                    hdr: ServiceClientSendHeader {
                        handle,
                        reply_buffer: [0u8; REPLY_BUF],
                        pending: false,
                        reply_ready: core::sync::atomic::AtomicBool::new(false),
                        sequences: super::arena::ClientSequences::new(),
                    },
                    callback,
                    _phantom: core::marker::PhantomData,
                },
            );
            // Phase-573 W2b — a raw place, not `&mut .. as *mut`: a pointer
            // made from a temporary reference is a child of it, and the
            // dispatcher's own write to the entry disables it, so the next
            // `call` through the handle would be UB.
            core::ptr::addr_of_mut!((*entry_ptr).hdr)
        };

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ServiceClient,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            try_process: service_client_callback_try_process::<Svc, F, REPLY_BUF>,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            drop_fn: drop_entry::<ServiceClientCallbackEntry<Svc, F, REPLY_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(service_name));
        // phase-397 W2 — this entry's arrivals mark its slot and wake this executor.
        // SAFETY: a `ServiceClientCallbackEntry<Svc, F, REPLY_BUF>` was written at `offset` just above.
        unsafe {
            self.arm_entry_wake::<ServiceClientCallbackEntry<Svc, F, REPLY_BUF>>(
                slot,
                offset,
                |e, w| nros_rmw::ClientTrait::register_waker(&e.hdr.handle, w),
            )
        };
        self.apply_node_default_sched(slot, node_id, None);
        Ok((self.handle_for(slot), hdr_ptr))
    }

    // ========================================================================
    // Guard condition registration
    // ========================================================================

    /// Register a guard condition with a callback, on no particular node.
    ///
    /// Returns both the [`HandleId`] for trigger configuration and a
    /// [`GuardCondition`] for triggering from other threads.
    ///
    /// **This is the ours-only PRIMITIVE, not the verb a user reaches for.**
    /// It was settled that the NODE owns a guard condition in all three
    /// languages, so the spelling an application writes is
    /// [`Node::create_guard_condition`](crate::executor::Node::create_guard_condition)
    /// — which is this function with a node bound, so the guard inherits that
    /// node's `SchedContext` like every other entity the node creates. This one
    /// stays because the executor is what owns the arena the flag lives in, and
    /// because an image with no node at all (a bare `Executor::open` plus a
    /// wake source) still has to be able to make one.
    pub fn register_guard_condition<F>(
        &mut self,
        callback: F,
    ) -> Result<(HandleId, GuardCondition<'s>), NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_guard_condition_on(None, callback)
    }

    /// The node-bound form of [`register_guard_condition`](Self::register_guard_condition).
    ///
    /// `node_id == None` is the legacy nodeless path and behaves exactly as
    /// `register_guard_condition` always did. With a node, the registered slot
    /// takes that node's default `SchedContext`, which is what "the node owns
    /// it" has to mean for a callback that shares one executor with every other
    /// sched task in the image.
    pub fn register_guard_condition_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        callback: F,
    ) -> Result<(HandleId, GuardCondition<'s>), NodeError>
    where
        F: FnMut() + 'static,
    {
        // #5778 -- the census hears every guard condition here, as every timer
        // in `register_timer_entry_with`.
        #[cfg(any(
            feature = "registration-observer",
            all(any(has_rmw, test), feature = "profile-mode")
        ))]
        let slot_seq = next_callback_slot_seq();
        #[cfg(feature = "registration-observer")]
        super::registration_observer::observe_callback_slot(
            super::registration_observer::ObservedCallbackSlot {
                kind: super::registration_observer::CallbackSlotKind::GuardCondition,
                period_ms: None,
                seq: slot_seq,
            },
        );
        let slot = self.next_entry_slot()?;
        let offset = self.arena_alloc::<GuardConditionEntry<F>>()?;

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut GuardConditionEntry<F>;
            core::ptr::write(
                entry_ptr,
                GuardConditionEntry {
                    flag: portable_atomic::AtomicBool::new(false),
                    callback,
                },
            );

            // Create a handle pointing to the flag in the arena
            // Phase-573 W2b — a raw place, like the client handles' pointers.
            // (A shared reference to an atomic would tolerate the entry's
            // writes; the one spelling keeps the class uniform.)
            let flag_ptr = core::ptr::addr_of!((*entry_ptr).flag);
            #[allow(unused_mut)]
            let mut guard_handle = GuardCondition::new(flag_ptr);
            // Phase 124.B.5 — wire the wake callback so trigger()
            // also signals the executor's wake_cv.
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            {
                // Issue 2727 -- the handle holds its own `Arc`, so a trigger
                // after the executor is dropped reaches live memory.
                let _ = self.wake_ctx_ptr();
                let ctx = self.wake_ctx.clone().expect("wake_ctx_ptr just set it");
                guard_handle.set_wake_cb(
                    nros_rmw_runtime_wake_cb,
                    nros_rmw_runtime_wake_cb_from_isr,
                    ctx,
                );
            }

            let meta = CallbackMeta {
                offset,
                kind: EntryKind::GuardCondition,
                arena_len: super::arena::ArenaLen::UNRECORDED,
                try_process: guard_try_process::<F>,
                has_data: guard_has_data::<F>,
                pre_sample: no_pre_sample,
                invocation: InvocationMode::OnNewData,
                drop_fn: drop_entry::<GuardConditionEntry<F>>,
            };
            self.emplace_entry(slot, meta, TraceName::Slot("guard", slot));
            #[cfg(all(any(has_rmw, test), feature = "profile-mode"))]
            super::profile::label_last(&alloc::format!("guard{slot_seq}"));
            self.apply_node_default_sched(slot, node_id, None);

            Ok((self.handle_for(slot), guard_handle))
        }
    }

    /// Register a device event source on no particular node: a fixed slot whose
    /// `callback` (the continuation) runs when a port signals the returned
    /// [`Completion`](super::device::Completion).
    ///
    /// The extension hook the device companion package and board code build
    /// on, not a ROS user API. Register before the first spin: the slot is
    /// claimed once, with no allocation beyond the arena. The continuation runs
    /// at the priority of the sched context the slot is bound to
    /// ([`bind_handle_to_sched_context`](Self::bind_handle_to_sched_context)),
    /// and in LET mode a completion is sampled at the start of the spin.
    pub fn register_device<F>(
        &mut self,
        callback: F,
    ) -> Result<(HandleId, super::device::Completion), NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_device_on(None, callback)
    }

    /// The node-bound form of [`register_device`](Self::register_device): the
    /// slot takes the node's default sched context.
    pub fn register_device_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        callback: F,
    ) -> Result<(HandleId, super::device::Completion), NodeError>
    where
        F: FnMut() + 'static,
    {
        let slot = self.next_entry_slot()?;
        let offset = self.arena_alloc::<DeviceEntry<F>>()?;

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut DeviceEntry<F>;
            #[allow(unused_mut)]
            let mut signal = super::device::DeviceSignal::new(slot);
            // The completion marks this slot ready through the attributed
            // wake path. The executor is the producer here, so it attributes
            // the slot itself: no backend has to accept a waker.
            #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
            {
                let _ = self.wake_ctx_ptr();
                signal.wake_ctx = self.wake_ctx.clone();
                if self.node_wake.is_some() && slot < super::entity_wake::SLOTS {
                    self.entity_attributed.set(slot);
                    self.entity_recheck.set(slot);
                }
            }
            core::ptr::write(
                entry_ptr,
                DeviceEntry {
                    signal,
                    sampled: false,
                    callback,
                },
            );
            let completion =
                super::device::Completion::new(core::ptr::addr_of!((*entry_ptr).signal));

            let meta = CallbackMeta {
                offset,
                kind: EntryKind::Device,
                arena_len: super::arena::ArenaLen::UNRECORDED,
                try_process: device_try_process::<F>,
                has_data: device_has_data::<F>,
                pre_sample: device_pre_sample::<F>,
                invocation: InvocationMode::OnNewData,
                drop_fn: drop_entry::<DeviceEntry<F>>,
            };
            self.emplace_entry(slot, meta, TraceName::Slot("device", slot));
            self.apply_node_default_sched(slot, node_id, None);

            Ok((self.handle_for(slot), completion))
        }
    }

    /// A guard condition the BACKEND triggers when the ROS
    /// graph changes. Upstream's `rcl_node_get_graph_guard_condition`, under
    /// this project's guard-condition shape.
    ///
    /// **The verb is upstream's, the shape is ours, and the difference is
    /// stated rather than silent.** `rcl_node_get_graph_guard_condition`
    /// RETURNS a borrowed handle to a guard the node owns, which the caller
    /// then adds to a wait set. The C API's thin-wrapper discipline forbids returning an owned
    /// handle across the C seam, we decline wait sets (one executor
    /// per RTOS task), and a guard condition here is created into CALLER
    /// storage with its callback bound at creation. So this CREATES one —
    /// exactly as [`register_guard_condition_on`] does — and differs from it
    /// only in who pulls the trigger.
    ///
    /// Order matters and is the reason this is one verb rather than two. The
    /// backend is asked whether it HAS a graph before a handle slot is
    /// consumed, so a caller on XRCE or uORB gets `Unsupported` and an
    /// unchanged executor, never a guard condition nothing will ever fire.
    ///
    /// [`register_guard_condition_on`]: Self::register_guard_condition_on
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub fn register_graph_change_guard_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        callback: F,
    ) -> Result<(HandleId, GuardCondition<'s>), NodeError>
    where
        F: FnMut() + 'static,
    {
        // The probe FIRST — see the doc comment. `supports_*` asks by
        // clearing, which is idempotent and costs nothing.
        if !self.supports_graph_change_callback() {
            return Err(NodeError::Transport(TransportError::Unsupported));
        }
        let (handle_id, guard) = self.register_guard_condition_on(node_id, callback)?;
        self.install_graph_change_guard(&guard)?;
        Ok((handle_id, guard))
    }

    /// The nodeless form of
    /// [`register_graph_change_guard_on`](Self::register_graph_change_guard_on),
    /// for an image with a session and no node — the same pairing
    /// [`register_guard_condition`](Self::register_guard_condition) has.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub fn register_graph_change_guard<F>(
        &mut self,
        callback: F,
    ) -> Result<(HandleId, GuardCondition<'s>), NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_graph_change_guard_on(None, callback)
    }

    /// The same two verbs on a build with no `rmw-cffi` backend seam, or no
    /// allocator — they REFUSE rather than disappear.
    ///
    /// The cfg'd-out spelling was the first shape and it was wrong in a way
    /// `just check fast` cannot see: `rclc_node_get_graph_guard_condition` is
    /// a C ABI symbol and calls this unconditionally, so a feature
    /// combination without the seam stopped `nros-c` from COMPILING
    /// (`check-build`'s `workspace-features`, which is the lane that unifies
    /// nothing and therefore sees each combination as a user would).
    ///
    /// Refusing is also the honest answer rather than a compile fix. The
    /// graph-change edge is installed on a SESSION through the backend seam;
    /// without that seam there is no backend to install it on, and the
    /// executor-owned target needs an allocator for the box the backend holds
    /// a pointer to. `Unsupported` is what a caller gets from a backend with
    /// no graph too, so the C entry point answers `RCL_RET_UNSUPPORTED` in
    /// both cases and a ported program sees one behaviour, not two.
    #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
    pub fn register_graph_change_guard_on<F>(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        callback: F,
    ) -> Result<(HandleId, GuardCondition<'s>), NodeError>
    where
        F: FnMut() + 'static,
    {
        let _ = (node_id, callback);
        Err(NodeError::Transport(TransportError::Unsupported))
    }

    /// The nodeless form on a build with no backend seam — see
    /// [`register_graph_change_guard_on`](Self::register_graph_change_guard_on).
    #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
    pub fn register_graph_change_guard<F>(
        &mut self,
        callback: F,
    ) -> Result<(HandleId, GuardCondition<'s>), NodeError>
    where
        F: FnMut() + 'static,
    {
        self.register_graph_change_guard_on(None, callback)
    }

    // ========================================================================
    // Timer control methods
    // ========================================================================

    /// Cancel a timer. A cancelled timer will not fire but still accumulates
    /// elapsed time. The timer can be restarted with [`reset_timer()`](Self::reset_timer).
    ///
    /// While the timer's callback runs in another
    /// thread's window, the cancel is recorded and applied when it returns.
    pub fn cancel_timer(&mut self, id: HandleId) -> Result<(), NodeError> {
        if self.defer_timer_op(id, super::types::SlotTag::CANCEL_PENDING)? {
            return Ok(());
        }
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .ok_or(NodeError::BufferTooSmall)?;
        if !matches!(meta.kind, EntryKind::Timer) {
            return Err(NodeError::BufferTooSmall);
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        // SAFETY: meta.offset points to a valid TimerEntry<F> which shares
        // layout with TimerHeader for its initial fields (both #[repr(C)]).
        let header = unsafe { &mut *(arena_ptr.add(meta.offset) as *mut TimerHeader) };
        header.cancelled = true;
        Ok(())
    }

    /// Reset a timer. Clears the cancelled state and resets the elapsed time
    /// to zero, so the timer starts a fresh period.
    ///
    /// Deferred like [`Self::cancel_timer`].
    pub fn reset_timer(&mut self, id: HandleId) -> Result<(), NodeError> {
        if self.defer_timer_op(id, super::types::SlotTag::RESET_PENDING)? {
            return Ok(());
        }
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .ok_or(NodeError::BufferTooSmall)?;
        if !matches!(meta.kind, EntryKind::Timer) {
            return Err(NodeError::BufferTooSmall);
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        let header = unsafe { &mut *(arena_ptr.add(meta.offset) as *mut TimerHeader) };
        header.cancelled = false;
        header.elapsed_us = 0;
        // Issue 1974 — a CLOCK timer advances by `now - last_clock_ns`, and a
        // cancelled timer is not polled, so its last reading is from when it
        // was cancelled (or, for `autostart = false`, registered). Without a
        // re-seed the first poll after this reset would credit the whole
        // cancelled interval as one step and fire at once — "a fresh period"
        // would hold for wall timers only. `Steady` reads no clock; its seed
        // stays 0 and is never read.
        header.last_clock_ns = header.clock_source.now_ns();
        Ok(())
    }

    /// Start this executor's timing NOW, as if it had just been opened.
    ///
    /// The first `spin_once` normally credits every timer with the time since
    /// the executor opened (the spin baseline is read at open), and a clock
    /// timer with the time since it registered. That is right while setup and
    /// the first spin are back to back. A boot that waits between them (the
    /// wall-clock resolution, which can take a few seconds with an SNTP source
    /// and no server) would otherwise reach its first spin owing every timer
    /// that wait: a `CatchUp` timer would replay it, a `Skip` timer would count
    /// it as overruns. Called once, before the first spin, it re-seeds the spin
    /// baseline and every timer's last clock reading; no timer has advanced
    /// yet, so nothing else needs resetting.
    pub fn restart_timing(&mut self) {
        if let Some(clock) = self.clock_us_fn {
            self.last_spin_end_us = Some(clock());
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        for meta in self.entries.iter().flatten() {
            if matches!(meta.kind, EntryKind::Timer) {
                // SAFETY: a live Timer entry's offset names its TimerHeader in
                // the arena, exactly as `reset_timer` reads it above.
                let header = unsafe { &mut *(arena_ptr.add(meta.offset) as *mut TimerHeader) };
                header.last_clock_ns = header.clock_source.now_ns();
            }
        }
    }

    /// phase-509 P9b item 2 -- record a cancel (`op` = `CANCEL_PENDING`) or a
    /// reset (`RESET_PENDING`) of the timer `id` when its callback runs in
    /// another thread's window, and answer `true`; `false` when it is not,
    /// and the caller applies the operation now. The later of the two wins.
    fn defer_timer_op(&mut self, id: HandleId, op: u8) -> Result<bool, NodeError> {
        let Some(slot) = self.resolve_handle(id) else {
            return Ok(false);
        };
        if !self.running_elsewhere(slot) {
            return Ok(false);
        }
        if !self.entries[slot]
            .as_ref()
            .is_some_and(|m| matches!(m.kind, EntryKind::Timer))
        {
            return Err(NodeError::BufferTooSmall);
        }
        let tag = &self.slot_tags[slot];
        tag.clear(super::types::SlotTag::CANCEL_PENDING | super::types::SlotTag::RESET_PENDING);
        tag.set(op);
        Ok(true)
    }

    /// phase-509 P9b item 2 -- apply the cancel or reset deferred while the
    /// timer in `slot` ran (`defer_timer_op`). Under the lock, its callback
    /// returned.
    fn apply_deferred_timer_op(&mut self, slot: usize) {
        let Some(tag) = self.slot_tags.get(slot) else {
            return;
        };
        let was =
            tag.clear(super::types::SlotTag::CANCEL_PENDING | super::types::SlotTag::RESET_PENDING);
        if was & (super::types::SlotTag::CANCEL_PENDING | super::types::SlotTag::RESET_PENDING) == 0
        {
            return;
        }
        let id = self.handle_for(slot);
        if was & super::types::SlotTag::CANCEL_PENDING != 0 {
            let _ = self.cancel_timer(id);
        } else {
            let _ = self.reset_timer(id);
        }
    }

    /// Check if a timer is cancelled.
    ///
    /// A cancel or reset still pending behind the
    /// timer's running callback is the answer, as if it had applied.
    pub fn timer_is_canceled(&self, id: HandleId) -> bool {
        if let Some(slot) = self.resolve_handle(id)
            && self.running_elsewhere(slot)
        {
            let f = self.slot_tags[slot].flags();
            if f & super::types::SlotTag::CANCEL_PENDING != 0 {
                return true;
            }
            if f & super::types::SlotTag::RESET_PENDING != 0 {
                return false;
            }
        }
        // `resolve_handle`, not `live_slot`: a running callback's dispatch
        // never writes `cancelled` (only `cancel_timer` / `reset_timer` do,
        // and they are deferred while it runs elsewhere), so the flag is read
        // as a plain field, through a raw pointer, with no reference to the
        // entry the callback holds.
        let meta = match self
            .entries
            .get(self.resolve_handle(id).unwrap_or(usize::MAX))
            .and_then(|e| e.as_ref())
        {
            Some(m) if matches!(m.kind, EntryKind::Timer) => m,
            _ => return false,
        };
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: `meta.offset` is this live entry's slot inside the arena.
        let header = unsafe { arena_ptr.add(meta.offset) as *const TimerHeader };
        // SAFETY: a Timer entry's arena slot starts with its `TimerHeader`;
        // see above for why the read races no write.
        unsafe { core::ptr::addr_of!((*header).cancelled).read() }
    }

    /// Get the period of a timer in milliseconds (truncated — see
    /// [`Self::timer_period_us`]), or `None` if the handle is not a
    /// valid timer.
    pub fn timer_period_ms(&self, id: HandleId) -> Option<u64> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?;
        let arena_ptr = self.arena.as_ptr() as *const u8;
        let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
        Some(header.period_us / 1000)
    }

    /// Get the period of a timer in microseconds, or `None` if the
    /// handle is not a valid timer.
    pub fn timer_period_us(&self, id: HandleId) -> Option<u64> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?;
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: same layout invariant as `timer_period_ms`.
        let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
        Some(header.period_us)
    }

    /// Which clock advances this timer, or `None` if the handle is not a valid
    /// timer.
    ///
    /// The state `rclcpp::TimerBase::get_clock()` reports. The
    /// header field is the one `arena::timer_try_process` reads, so the answer
    /// is the dispatcher's own rather than a copy a wrapper kept beside it: a
    /// wall timer answers [`TimerClockSource::Steady`], a clock timer the
    /// source it was registered with.
    pub fn timer_clock_source(&self, id: HandleId) -> Option<TimerClockSource> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?;
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: same layout invariant as `timer_period_us`.
        let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
        Some(header.clock_source)
    }

    /// Swap a registered timer's period, in microseconds, returning the one
    /// it had — or `None` if the handle is not a valid timer.
    ///
    /// `TimerHeader::period_us` is the number `arena::timer_try_process`
    /// compares `elapsed_us` against, so this writes the period the
    /// DISPATCHER honours rather than a second copy of it (RFC-0019). The C
    /// entry point `rcl_timer_exchange_period` also keeps
    /// `rcl_timer_t::period_ns` in step, because that field is the
    /// registration input a later `rclc_executor_add_timer` would re-read.
    ///
    /// `elapsed_us` is deliberately NOT rewound, which is rcl's own behaviour:
    /// `rcl_timer_exchange_period` swaps the period and touches nothing else,
    /// so a timer shortened below its accumulated elapsed time becomes ready
    /// at once and one lengthened past it simply waits longer. A caller that
    /// wants the new period to start fresh calls
    /// [`reset_timer`](Self::reset_timer) after it.
    ///
    /// phase-417 W5.c — the Rust half of `c:timer_exchange_period`, the last
    /// timer row the C ledger filed as `gap`. The answer lives here and only
    /// the spelling lives in the wrapper, the same split
    /// [`timer_elapsed_us`](Self::timer_elapsed_us) made.
    pub(crate) fn exchange_timer_period_us(
        &mut self,
        id: HandleId,
        new_period_us: u64,
    ) -> Option<u64> {
        let offset = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?
            .offset;
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        // SAFETY: same layout invariant as `timer_period_us`.
        let header = unsafe { &mut *(arena_ptr.add(offset) as *mut TimerHeader) };
        let old_period_us = header.period_us;
        header.period_us = new_period_us;
        Some(old_period_us)
    }

    /// Set a timer's overrun policy. Timers default to
    /// [`TimerOverrunPolicy::Skip`]; switch to
    /// [`TimerOverrunPolicy::CatchUp`] for timers whose every activation
    /// is a unit of work that must not be lost.
    pub fn set_timer_overrun_policy(
        &mut self,
        id: HandleId,
        policy: TimerOverrunPolicy,
    ) -> Result<(), NodeError> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .ok_or(NodeError::BufferTooSmall)?;
        if !matches!(meta.kind, EntryKind::Timer) {
            return Err(NodeError::BufferTooSmall);
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        // SAFETY: same layout invariant as `cancel_timer`.
        let header = unsafe { &mut *(arena_ptr.add(meta.offset) as *mut TimerHeader) };
        header.overrun_policy = policy;
        Ok(())
    }

    /// Periods this timer missed and dropped under
    /// [`TimerOverrunPolicy::Skip`], or `None` if the handle
    /// is not a valid timer.
    ///
    /// Monotonic and saturating. A growing count is the on-target signal
    /// that a tier is not keeping up with its declared cadence — the
    /// symptom an external observer would otherwise have to infer by
    /// differencing timestamps.
    pub fn timer_overruns(&self, id: HandleId) -> Option<u32> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?;
        let arena_ptr = self.arena.as_ptr() as *const u8;
        let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
        Some(header.overruns)
    }

    /// Microseconds accumulated since this timer last fired, or `None` if the
    /// handle is not a valid timer.
    ///
    /// This is `TimerHeader::elapsed_us` — the SAME counter
    /// `arena::timer_try_process` compares against the period and rewinds on
    /// every activation, so it is the executor's own answer rather than a
    /// second one derived from a clock. `None` is not "zero elapsed": a caller
    /// that cannot tell them apart reports a timer that has just fired and a
    /// handle that is not a timer identically.
    ///
    /// phase-417 W5.c — added because the state was already here and nothing
    /// exposed it, which is why `c:timer_get_time_since_last_call` and
    /// `c:timer_is_ready` were both filed as gaps. The C forwarders
    /// (`rcl_timer_get_time_since_last_call`, `rcl_timer_is_ready`) read
    /// this; RFC-0019 puts the answer in Rust and only the spelling in the
    /// wrapper.
    pub(crate) fn timer_elapsed_us(&self, id: HandleId) -> Option<u64> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?;
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: same layout invariant as `timer_period_us`.
        let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
        Some(header.elapsed_us)
    }

    /// Would this timer fire on the next dispatch pass? `None` if the handle
    /// is not a valid timer.
    ///
    /// The predicate is `arena::timer_try_process`'s own guard, in the same
    /// order: a cancelled timer is never ready, a one-shot that already fired
    /// is never ready again, and otherwise readiness is `elapsed >= period`.
    /// Keeping the two in one shape is the point — a readiness answer that
    /// disagrees with the dispatcher is worse than no answer at all.
    pub(crate) fn timer_is_ready(&self, id: HandleId) -> Option<bool> {
        let meta = self
            .entries
            .get(self.live_slot(id))
            .and_then(|e| e.as_ref())
            .filter(|m| matches!(m.kind, EntryKind::Timer))?;
        let arena_ptr = self.arena.as_ptr() as *const u8;
        // SAFETY: same layout invariant as `timer_period_us`.
        let header = unsafe { &*(arena_ptr.add(meta.offset) as *const TimerHeader) };
        if header.cancelled || (header.oneshot && header.fired) {
            return Some(false);
        }
        Some(header.elapsed_us >= header.period_us)
    }

    /// Nanoseconds until this timer next fires — NEGATIVE when it is overdue.
    /// `None` if the handle is not a valid timer.
    ///
    /// THE computation, and it has to be: rcl's own pair are
    /// `next_call_time` and `next_call_time - now`, so upstream cannot have
    /// them disagree either. Before this it lived in `nros-c`
    /// (~~`remaining_period_ns`~~ + `time_until_next_call_ns_of`), and the C++
    /// half of `cpp:Timer::time_until_trigger` would have been a second
    /// derivation of the same subtraction in a second crate — the shape
    /// CLAUDE.md's "fix the CLASS, add ONE shared helper rather than a second
    /// spelling" rule names. `nros-c` forwards here now; so does `nros-cpp`.
    ///
    /// **The unit is nanoseconds and the RESOLUTION is microseconds.** The
    /// arena's timer accounting is microsecond-based, so this is a
    /// microsecond quantity scaled by 1000. The unit is rcl's; the resolution
    /// is ours.
    ///
    /// Saturating rather than wrapping: `period_us` and `elapsed_us` are both
    /// `u64`, so their difference in nanoseconds can leave `i64` in either
    /// direction, and a wrap would turn "overdue by a lot" into "due in a
    /// long time" — the sign is the whole answer here.
    pub fn timer_time_until_next_call_ns(&self, id: HandleId) -> Option<i64> {
        let period_us = self.timer_period_us(id)?;
        let elapsed_us = self.timer_elapsed_us(id)?;
        let delta_ns = (period_us as i128 - elapsed_us as i128).saturating_mul(1_000);
        Some(if delta_ns > i64::MAX as i128 {
            i64::MAX
        } else if delta_ns < i64::MIN as i128 {
            i64::MIN
        } else {
            delta_ns as i64
        })
    }

    // ========================================================================
    // spin_once (three-phase: readiness -> trigger -> dispatch)
    // ========================================================================

    /// Drive I/O and dispatch registered callbacks once.
    ///
    /// Three-phase execution:
    /// 1. **Readiness scan** — query each handle's `has_data()`.
    /// 2. **Trigger evaluation** — check if the executor-level trigger passes.
    /// 3. **Dispatch** — invoke callbacks according to their `InvocationMode`.
    ///
    /// Returns a [`SpinOnceResult`] with counts of processed items and errors.
    ///
    /// # Arguments
    /// * `timeout` — upper bound on the I/O wait. Saturated at
    ///   `i32::MAX` ms (~24 days) for the underlying transport call.
    ///
    /// Phase 84.D7: unified on `core::time::Duration`. The previous
    /// `timeout_ms: i32` signature had a latent footgun where
    /// `spin_once(-1)` silently froze timers while still polling I/O;
    /// `Duration` has no negative sentinel.
    /// Consecutive `drive_io` failures on the primary session (issue 0324).
    ///
    /// `0` means the last drive succeeded. A value that keeps climbing across
    /// spins is a session that is no longer doing I/O — router gone, lease
    /// expired, socket closed — which otherwise presents as a node that spins
    /// `Ok(())` forever while publishing nowhere and firing no callbacks.
    ///
    /// Transient failures happen, so a single non-zero reading is not a fault;
    /// a threshold (say, "more than a few consecutive spins") is the useful
    /// signal. Extra (bridge / multi-domain) sessions are best-effort and are
    /// deliberately NOT counted here.
    pub(crate) fn session_io_failures(&self) -> u32 {
        self.consecutive_io_failures
    }

    /// Whether the primary session drove I/O successfully on the last spin.
    ///
    /// Convenience over [`ExecutorFfi::session_io_failures`](crate::executor::ffi::ExecutorFfi::session_io_failures) for the common
    /// "is my transport alive?" check.
    pub fn session_io_healthy(&self) -> bool {
        self.consecutive_io_failures == 0
    }

    /// Whether the primary session is LOST: the peer is reachable and no
    /// longer holds it, so it will never do I/O again.
    ///
    /// On XRCE this is an Agent that restarted: it answers the session's
    /// liveness probe with "no session". The backend sends that probe by
    /// itself after `XRCE_SESSION_PROBE_MS` of silence (1000 ms by default),
    /// so a loop that only calls [`spin_once`](Self::spin_once) sees this turn
    /// `true` about a second after the new Agent is up, even on a link with no
    /// traffic. An Agent that is merely DOWN leaves it `false`: if the same
    /// Agent comes back, the session carries on.
    ///
    /// It does not clear. The remedy is to drop this executor and open a new
    /// one, then create the nodes and entities again. Over caller-supplied
    /// backing, [`open_in`](Self::open_in) with the same backing works once
    /// the old executor is dropped; the `alloc` [`open`](Self::open) family
    /// gives its default backing back on drop, so re-opening through it costs
    /// no new allocation either.
    pub fn session_lost(&self) -> bool {
        self.session_lost
    }

    /// Drive I/O once, then dispatch EVERY callback that is ready — the tick
    /// primitive the rest of the family is built from.
    ///
    /// OURS-ONLY: rclcpp's `spin_once` executes the NEXT ready item
    /// and has no timeout; rclpy's is `spin_once(node, timeout_sec)`. Ours is a
    /// blocking wait with a budget, which an RTOS task that must not spin-poll
    /// needs and which neither upstream has a verb for. What it DOES when work
    /// is ready is rclcpp's `spin_some` — the whole ready set, one pass
    /// — so [`spin_some`](Self::spin_some) is the drain verb and
    /// this is the waiting one.
    ///
    /// `timeout` is the upper bound on the I/O wait. It is
    /// carried in MICROSECONDS all the way to the park (an
    /// `as_millis()` here truncated `from_micros(500)` to `0`, and a zero
    /// timeout selects the non-blocking path, so a sub-millisecond `spin()`
    /// was a 100 % CPU loop with no warning); the conversion to whatever the
    /// platform primitive accepts happens once, at the park, and rounds UP.
    /// `Duration` has no negative sentinel, which is what the old
    /// `timeout_ms: i32` signature used to silently mean "freeze the timers
    /// and poll I/O forever".
    pub fn spin_once(&mut self, timeout: core::time::Duration) -> SpinOnceResult {
        let mut discarded = None;
        self.spin_once_capturing(timeout, &mut discarded)
    }

    /// The first spin of this executor seals its nodes' rows of the declared
    /// endpoint inventory: an `init` endpoint of theirs is refused from now
    /// on, and one that was never created fails this spin, naming its row.
    ///
    /// Runs once; the verdict is kept, so every later call returns the same
    /// error. `Ok` in an image with no declared inventory. The nodes are the
    /// executor's node table plus its own identity.
    pub(crate) fn seal_inventory(&mut self) -> Result<(), NodeError> {
        if self.inventory_seal.is_none() {
            let (own_name, own_ns) = (self.node_name.as_str(), self.namespace.as_str());
            let nodes = &self.nodes;
            let missing = crate::declared_inventory::seal(|fqn| {
                crate::declared_inventory::node_is(fqn, own_name, own_ns)
                    || nodes
                        .iter()
                        .any(|r| crate::declared_inventory::node_is(fqn, &r.name, &r.namespace))
            });
            self.inventory_seal = Some(missing);
            if let Some(entry) = missing {
                let err = NodeError::InventoryRefused {
                    entry: Some(entry),
                    reason: crate::declared_inventory::InventoryRefusal::InitMissing,
                };
                nros_log::log_error!(nros_log::get_logger("nros"), "spin: {}", err);
            }
        }
        match self.inventory_seal.flatten() {
            Some(entry) => Err(NodeError::InventoryRefused {
                entry: Some(entry),
                reason: crate::declared_inventory::InventoryRefusal::InitMissing,
            }),
            None => Ok(()),
        }
    }

    // RFC-0108 D9, issue 2675.
    /// [`spin_once`](Self::spin_once) through a raw pointer, for a caller
    /// whose callbacks may call back into this executor.
    ///
    /// A C or C++ callback reaches the executor again from its handle, a raw
    /// pointer, and derives a fresh reference each time. `spin_once(&mut
    /// self)` would hold a protected `&mut` across that callback, so any such
    /// re-entry is undefined behaviour. This entry holds none: the pass works
    /// from `this` and re-derives its reference after every callback. Every
    /// FFI spin entry calls this, never `spin_once`.
    ///
    /// # Safety
    /// `this` points at a live executor. For the whole call, nothing reaches
    /// the executor except through `this` (or a pointer derived from it, or
    /// the handle it was derived from) on this thread, and no reference to the
    /// executor is live in the caller.
    pub unsafe fn spin_once_raw(this: *mut Self, timeout: core::time::Duration) -> SpinOnceResult {
        let mut discarded = None;
        // SAFETY: the caller's contract is `pass`'s for an owned pass.
        unsafe { Self::pass(this, PassMode::Owned, timeout, &mut discarded) }
    }

    /// [`spin_once`](Self::spin_once), plus the FIRST failing callback's
    /// error.
    ///
    /// phase-427 — [`SpinOnceResult`] counts errors and drops their values,
    /// and `SpinOnceResult` is `Copy`, so widening it to carry a
    /// (non-`Copy`, `alloc`-variant-bearing) [`TransportError`] would change a
    /// public type every consumer copies. The value is needed in exactly one
    /// place — `SpinOptions::stop_on_first_error`, where `spin` has to return
    /// the first error rather than a count — so it is threaded out through an
    /// out-parameter that lives in the caller's frame. Nothing is added to
    /// `Executor`, so a no-alloc image pays nothing for it.
    ///
    /// `first_error` is written at most once: subsequent failures in the same
    /// pass are counted in the result and their values dropped, exactly as
    /// before.
    fn spin_once_capturing(
        &mut self,
        timeout: core::time::Duration,
        first_error: &mut Option<TransportError>,
    ) -> SpinOnceResult {
        // SAFETY: `self` is exclusive for the whole call, and an owned pass
        // never releases the executor's lock (`PassMode::Owned`), so nothing
        // else reaches the executor while it runs.
        unsafe { Self::pass(self, PassMode::Owned, timeout, first_error) }
    }

    /// One pass, over a raw executor pointer (phase-509 P9b item 2, RFC-0108
    /// "As built in P9b"). See [`PassMode`]: an owned pass is the
    /// `spin_once` every image ran before; a shared pass releases the
    /// executor's lock around each user callback, and a band pass runs one
    /// worker's band.
    ///
    /// No `&mut Self` lives across a callback window: `s` is re-derived from
    /// `this` after each one, and nothing borrowed from the executor before a
    /// window is used after it.
    ///
    /// # Safety
    /// `this` points at a live executor. For `PassMode::Owned`, nothing else
    /// reaches it for the call. Otherwise the executor's lock is installed and
    /// held exactly once by the calling thread, and every other thread that
    /// reaches the executor takes the lock first.
    unsafe fn pass(
        this: *mut Self,
        mut mode: PassMode<'_>,
        timeout: core::time::Duration,
        first_error: &mut Option<TransportError>,
    ) -> SpinOnceResult {
        // SAFETY: the caller's contract; re-derived after every window.
        #[allow(unused_mut)]
        let mut s: &mut Self = unsafe { &mut *this };
        // Issue 1705 — releases deferred behind a dispatch that has since
        // finished are completed here, before this pass looks at the entries.
        s.reap_deferred_releases();
        // phase-509 P9b item 2 -- the lock this pass releases around each
        // user callback (and, item 3, around its park): only a shared or band
        // pass, and only when the lock can tell the callback's thread from
        // the others. `None` -- an owned pass, or no lock -- runs the whole
        // pass under the caller's hold.
        let window_lock = match mode {
            PassMode::Owned => None,
            _ => s.exec_lock.filter(|l| l.opens_windows()),
        };
        // #6466 -- a pass that releases the lock around its callbacks claims
        // its slots first, under the lock, before its prelude (whose park also
        // releases it). Another such pass over any of them is refused at once:
        // it would dispatch from the same slots while this one's callback runs.
        // A pass that never opens a window holds the lock throughout, so it
        // cannot overlap one and claims nothing.
        let _claim = if window_lock.is_some() {
            let mask = match &mode {
                PassMode::Band(w) => s.band_slots(w.level, w.band),
                _ => s.band_slots(s.worker.level, s.worker.band),
            };
            if s.pass_claimed.intersects(mask) {
                let mut refused = SpinOnceResult::new();
                refused.refused = 1;
                return refused;
            }
            s.pass_claimed |= mask;
            Some(PassClaim { exec: this, mask })
        } else {
            None
        };
        // phase-509 P9b item 2 -- the owned and shared passes run the
        // executor's own worker's prelude (sim time, services, jitter, the
        // park, the transport drive); a band pass runs its own clock and
        // (item 3) its own park.
        //
        // SAFETY: the caller's contract is the preludes'; `s` is not used
        // across the call and is derived again after it.
        let (now_us_this_spin, delta_us) = match &mut mode {
            PassMode::Band(w) => unsafe { Self::band_prelude(this, window_lock, w, timeout) },
            _ => unsafe { Self::owned_prelude(this, window_lock, timeout) },
        };
        // SAFETY: the prelude returns holding the lock again.
        s = unsafe { &mut *this };
        // phase-521 W8 (c) -- the park slot yielded to its framework's
        // scheduler: nothing is due (the bound was not zero) and nothing is
        // pending, so there is nothing to scan. The sched task runs again when its
        // work item is scheduled.
        if core::mem::take(&mut s.worker.park_yielded) {
            return SpinOnceResult::new();
        }
        // phase-509 P9b item 2 -- this pass's band (every level for the
        // one-level worker) and its slots. The scan, the sweep and the drain
        // see only these, so a worker never takes another band's work.
        let (level, band) = match &mode {
            PassMode::Band(w) => (w.level, w.band),
            _ => (s.worker.level, s.worker.band),
        };
        let band_mask = s.band_slots(level, band);
        let is_band_pass = matches!(mode, PassMode::Band(_));
        let window_thread = window_lock.and_then(|l| l.current_thread()).unwrap_or(0);

        let arena_ptr = s.arena.as_mut_ptr() as *mut u8;

        // Phase 1: Readiness scan (Phase 110.A.b — backed by FifoReadySet).
        //
        // `bits` carries data-readiness only (used by trigger eval +
        // by `InvocationMode::OnNewData`). `always_mask` carries the
        // `InvocationMode::Always` entries that fire regardless of
        // data presence. The dispatcher drains `bits | always_mask`
        // after the trigger passes. phase-509 P2 -- in dispatch-level
        // order (the sched context's bucket, and inside `Normal` the
        // node's rank), registration order (lowest bit first) among
        // equals, so an image whose nodes hold one rank is bit-identical
        // to the pre-refactor `for (i, meta) in entries.iter().enumerate()`
        // loop.
        use super::slot_mask::SlotMask;
        let mut bits = SlotMask::EMPTY;
        let mut count: usize = 0;
        let mut non_timer_mask = SlotMask::EMPTY;
        // Issue 2162 -- the guard conditions. A ready guard passes
        // `Trigger::Any` like a ready subscription does (rclc's
        // `rclc_executor_trigger_any` counts every handle), but an IDLE guard
        // never holds `Any` or `All` back, so it stays out of `non_timer_mask`.
        let mut guard_mask = SlotMask::EMPTY;
        let mut always_mask = SlotMask::EMPTY;

        // phase-397 W3 (RFC-0084) — an ATTRIBUTED slot's readiness is pushed,
        // not probed. Its arrivals set its bit in the ready word (W2), so the
        // bit is read and `has_data` is not called. Three cases still ask:
        //
        // - a slot in `entity_recheck`, which may hold data no arrival will
        //   announce again (see the field);
        // - a subscription with a status-event callback (issue 2060,
        //   `entity_status_polled`), whose backend polls those events there;
        // - a slot whose backend cannot attribute (XRCE, uORB, a timer, a
        //   guard condition), exactly as before.
        //
        // The bit means the data ARRIVED, not that it is still PRESENT: an
        // arrival that races a drain may dispatch to an empty queue, and every
        // `try_process` already answers `Ok(false)` to that. A bit cleared
        // before its dispatch would lose a message; one that over-reports
        // costs one empty call.
        //
        // The word is taken AFTER the wait and the drive above, so it holds
        // every arrival that ended this spin's park, including those a
        // single-threaded backend delivered inside `drive_io`. One that lands
        // after the take stays in the word and has signalled the wake, so the
        // next spin does not park on it.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        let (attributed, arrived, recheck) = {
            let attributed = s.entity_attributed;
            // phase-509 P9b item 2 -- only this band's arrivals: another
            // band's bits stay in the word for its worker.
            let arrived = s
                .wake_ctx
                .as_ref()
                .map_or(SlotMask::EMPTY, |ctx| take_band_bits(&ctx.ready, band_mask));
            let recheck = s.entity_recheck & band_mask;
            s.entity_recheck = s.entity_recheck.and_not(band_mask);
            // Issue 2060 — a slot whose status events are polled from
            // `has_data` is asked every pass, like a recheck that never
            // drains. It is folded in AFTER the clear, so it never leaks into
            // `entity_recheck` and leaves the moment its entry is released.
            let recheck = recheck | (s.entity_status_polled & band_mask);
            (attributed, arrived & attributed, recheck & attributed)
        };
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        let (attributed, arrived, recheck) = (SlotMask::EMPTY, SlotMask::EMPTY, SlotMask::EMPTY);
        // Attributed slots the scan could not settle (held mid-dispatch).
        let mut carry = SlotMask::EMPTY;
        let mut probes: u32 = 0;

        for (i, meta) in s.entries.iter().enumerate() {
            let Some(meta) = meta else { continue };
            if !band_mask.test(i) {
                continue;
            }
            let bit = SlotMask::bit(i);
            if Self::slot_held(s.slot_tags, i) {
                carry |= (arrived | recheck) & bit;
                continue;
            }
            {
                let pushed = attributed.test(i);
                let ready = if pushed && arrived.test(i) {
                    true
                } else if pushed && !recheck.test(i) {
                    false
                } else {
                    probes = probes.wrapping_add(1);
                    let data_ptr = unsafe { arena_ptr.add(meta.offset) as *const u8 };
                    unsafe { (meta.has_data)(data_ptr) }
                };
                if ready {
                    bits |= bit;
                }
                match meta.kind {
                    EntryKind::Timer => {}
                    EntryKind::GuardCondition => guard_mask |= bit,
                    _ => non_timer_mask |= bit,
                }
                if matches!(meta.invocation, InvocationMode::Always) {
                    always_mask |= bit;
                }
                count += 1;
            }
        }
        // #6328 / #6572 -- the instant each ready slot was first seen, the
        // release a response is measured from. This pass's own clock read,
        // and before the deferral below, so a deferred job keeps it until the
        // drain runs it. A timer is "ready" every pass (`always_ready`), so a
        // stamp would date from long before it was due: a timer's release is
        // its due instant, taken at its dispatch (`timer_release_us`).
        if let Some(now) = now_us_this_spin {
            let stamped = (bits & (non_timer_mask | guard_mask)).and_not(always_mask);
            if !stamped.is_empty() {
                Self::mark_ready_slots(s.callback_counters, stamped, now);
            }
        }
        // Issue 2146 -- a DEFERRED slot that is ready is queued for the
        // host's drain (and its notifier called), never dispatched here, and
        // takes no part in the trigger. Taken out before the recheck below:
        // the drain asks for the recheck when it runs the callback.
        if !s.deferred_mask.is_empty() {
            bits = s.defer_ready(bits);
            non_timer_mask = non_timer_mask.and_not(s.deferred_mask);
            always_mask = always_mask.and_not(s.deferred_mask);
        }
        // Every attributed slot that was ready is asked again next spin: a
        // dispatch takes what one call takes, and a trigger that does not
        // pass dispatches nothing, so either may leave data behind.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        {
            s.entity_recheck |= carry | (bits & attributed);
            s.readiness_probes = s.readiness_probes.wrapping_add(probes);
        }
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        let _ = (carry, probes);

        // phase-462 W5b — an armed deadline row's arrival evidence.
        if !bits.is_empty() && !s.age_table.is_empty() {
            super::monitor::credit_arrivals(s.age_table, bits);
        }

        let snapshot = ReadinessSnapshot { bits, count };

        // Phase 2: Trigger evaluation
        let trigger_passes = match &s.trigger {
            // Issue 2162 -- a triggered guard beside an idle subscription
            // waited for unrelated traffic (possibly forever) while `Any`
            // read only `non_timer_mask`. The `non_timer_mask == 0` arm is
            // unchanged: a timer/guard-only executor still passes every spin.
            Trigger::Any => {
                bits.intersects(non_timer_mask | guard_mask) || non_timer_mask.is_empty()
            }
            Trigger::All => bits.contains_all(non_timer_mask),
            Trigger::One(id) => snapshot.is_ready(*id),
            Trigger::AllOf(set) => snapshot.all_ready(*set),
            Trigger::AnyOf(set) => snapshot.any_ready(*set),
            Trigger::Always => true,
            Trigger::Predicate(f) => f(&snapshot),
            Trigger::RawPredicate { callback, context } => {
                // Convert ReadinessSnapshot bitmask to a bool array for the C callback
                let mut ready_array = [false; MAX_CALLBACK_SLOTS];
                for (i, slot) in ready_array
                    .iter_mut()
                    .enumerate()
                    .take(snapshot.count.min(MAX_CALLBACK_SLOTS))
                {
                    *slot = snapshot.bits.test(i);
                }
                // SAFETY: The callback and context are provided by the C API caller.
                // The ready_array is valid for snapshot.count elements.
                unsafe { callback(ready_array.as_ptr(), snapshot.count, *context) }
            }
        };

        if !trigger_passes {
            // Timers still need delta accumulation even when trigger doesn't pass
            //
            // phase-8 — `.enumerate()` (rather than a bare `.flatten()`) because
            // `try_process` now carries the entry's slot index for the callback
            // trace hooks. This sweep FIRES timer callbacks, so it is a real
            // dispatch path and must attribute them like the drain below does.
            //
            // phase-474 I6 -- and it must TIME them like the drain does. This
            // is the path every timer takes on a node that also subscribes
            // (the default `Trigger::Any` fails whenever no subscription has
            // a sample), and it measured nothing, so `max-latency-runtime`
            // never judged a timer path: the safety island's 250 ms overrun of
            // a 206 ms path stored no verdict. One clock read before and one
            // after each timer's `try_process`, only when a latency contract
            // exists and a clock is injected; the publish-count snapshot is a
            // fixed array on the stack, nothing allocates. The measured span
            // is callback entry to exit, as in the drains; release jitter is
            // `release-jitter-runtime`'s.
            let mon_table = s.monitor_table;
            // phase10-B3 -- the route rule reads the same clock and snapshot:
            // a timer tick is where a sampled route's output is published.
            let lat_clock = s.clock_us_fn.filter(|_| {
                mon_table.iter().any(|m| m.max_latency_ms > 0)
                    || super::monitor::route_active(mon_table)
            });
            for i in 0..s.entries.len() {
                let Some(meta) = s.entries[i].as_ref() else {
                    continue;
                };
                if matches!(meta.kind, EntryKind::Timer)
                    && band_mask.test(i)
                    && !Self::slot_held(s.slot_tags, i)
                {
                    let data_ptr = unsafe { arena_ptr.add(meta.offset) };
                    let try_process = meta.try_process;
                    let timer_pre = Self::timer_steady_state(meta, arena_ptr);
                    let counts_before = snapshot_pub_counts(mon_table, lat_clock.is_some());
                    // #6328 -- read whenever a clock is installed, not only
                    // for the latency rule: the callback counters time every
                    // job, and this sweep is where most timers fire.
                    let sweep_clock = s.clock_us_fn;
                    let start_us = sweep_clock.map(|c| c());
                    Self::begin_dispatch(s.slot_tags, i);
                    // phase-509 P9b item 2 -- the callback window: see the
                    // drain below.
                    let mut rec = super::exec_lock::Running {
                        slot: i,
                        thread: window_thread,
                        next: core::ptr::null_mut(),
                    };
                    // #6379 -- the record's link before the window, so on any
                    // exit (an unwind out of the callback too) the window
                    // closes first and the link drops under the lock.
                    // SAFETY: the pass holds the lock; `s` is not used again
                    // until it is derived afresh below.
                    let link = window_lock.map(|_| unsafe { Self::link_window(this, &mut rec) });
                    let window = window_lock.map(super::exec_lock::Window::open);
                    // phase-463 W7 -- the host profile times this sweep too:
                    // it is the path every timer of a node that also
                    // subscribes takes (see above), so missing it measured
                    // the talker's timer at zero invocations.
                    //
                    // The OFF arm is the original `let _ =`, untouched, and
                    // that is MEASURED rather than tidy: every binding tried
                    // in its place (`let _p`, `let p; drop(p)`) moved
                    // `spin_once_capturing` by 49-64 B in the Zephyr image
                    // (phase-463 W5 I3c). Hence the second `unsafe` block,
                    // recorded in the unsafe census.
                    #[cfg(feature = "profile-mode")]
                    super::profile::dispatch_begin(arena_ptr as usize, i);
                    // #6328 -- the result is kept: a timer polled before it
                    // was due did no work and is no job for its counters.
                    let processed = unsafe { try_process(data_ptr, delta_us, i as u8) };
                    let swept_work = matches!(processed, Ok(true));
                    #[cfg(feature = "profile-mode")]
                    super::profile::dispatch_end(swept_work);
                    // Read before the lock is taken back, so a wait for it
                    // is not counted as the callback's latency.
                    let swept_end_us = start_us.and(sweep_clock).map(|c| c());
                    drop(window);
                    // The lock (if any) is held again: unlink.
                    drop(link);
                    // RFC-0108 D9 (issue 2675) -- derived again after EVERY
                    // callback, windowed or not: the callback may have called
                    // back into the executor from its own handle, which a
                    // reference held across it would alias.
                    // SAFETY: the lock (if any) is held again; nothing
                    // borrowed from the executor before the callback is used
                    // after it.
                    s = unsafe { &mut *this };
                    // #6572 -- this sweep is where most timers fire, and it
                    // judged no deadline at all: it judges the response here as
                    // the drain does. `Skip`'s containment (masking the SC's
                    // other callbacks for the pass) belongs to the drain; here a
                    // miss is reported and acted on, and the sweep goes on.
                    let mut swept_misses: heapless::Vec<
                        super::monitor::Violation,
                        { super::monitor::MAX_VIOLATIONS },
                    > = heapless::Vec::new();
                    let mut swept_skip = 0u64;
                    let release = Self::timer_release_us(timer_pre, delta_us, now_us_this_spin);
                    s.finish_job(
                        i,
                        swept_work,
                        start_us.zip(swept_end_us),
                        release,
                        &mut swept_misses,
                        &mut swept_skip,
                    );
                    for v in swept_misses {
                        s.violations.record(v);
                    }
                    // #6636 -- the `min_rate` gap rule judges each publish at
                    // the end of the dispatch that made it.
                    if let Some(end_us) = swept_end_us {
                        let violations = &mut s.violations;
                        super::monitor::stamp_publishes(
                            mon_table,
                            &mut s.monitor_states,
                            end_us,
                            |v| violations.record(v),
                        );
                    }
                    if let (Some(end_us), Some(t0), Some(_)) = (swept_end_us, start_us, lat_clock) {
                        let elapsed_us = end_us.saturating_sub(t0).min(u32::MAX as u64) as u32;
                        attribute_latency(mon_table, true, &counts_before, elapsed_us);
                        let hook = s.reaction_hook.filter(|_| s.violations.counts.armed);
                        let violations = &mut s.violations;
                        super::monitor::route_judge(
                            mon_table,
                            &counts_before,
                            end_us,
                            |row, v, record, react| {
                                if react {
                                    call_route_reaction(hook, mon_table, row, &v, end_us);
                                }
                                if record {
                                    violations.record(v)
                                }
                            },
                        );
                    }
                    s.finish_dispatch(i);
                }
            }

            // phase-509 P9b item 2 -- the executor-wide chores below are the
            // executor's own worker's. Issue 2020 -- the band's own
            // components' ticks are the band's.
            if is_band_pass {
                // SAFETY: the pass's contract; `s` is not used after it.
                unsafe { Self::tick_components(this, Some(level)) };
                return SpinOnceResult::new();
            }

            let mut user_rec = super::exec_lock::Running {
                slot: super::exec_lock::NOT_A_SLOT,
                thread: 0,
                next: core::ptr::null_mut(),
            };
            // #5771 -- the parameter and lifecycle callbacks below run with
            // the lock held and no window, so mark this thread as in user
            // code: an in-callback refusal asked from inside one must hold on
            // the band road too, where no `in_dispatch` flag is set.
            // #6379 -- a guard: unlinked on every exit, an unwind too. Marked
            // through `this`, the pass's root pointer, and `s` derived afresh
            // after: the guard's stored pointer then outlives every later use
            // of `s`, so the unlink an unwind runs writes through a pointer no
            // reference has invalidated. The normal path releases through `s`.
            // SAFETY: the pass holds the lock across the region; `user_rec`
            // outlives the mark; `s` is not used between the two lines.
            let user_mark = unsafe { Self::mark_user_code(this, &mut user_rec) };
            s = unsafe { &mut *this };

            // Parameter services live outside the arena and must be processed
            // regardless of trigger state, otherwise ROS 2 param queries time out.
            #[cfg(feature = "param-store")]
            {
                #[allow(unused_mut)] // only the services add to it
                let mut handled = 0usize;
                #[cfg(feature = "param-services")]
                if let Some(params) = &mut s.params {
                    {
                        let crate::param_store::ParamState {
                            server,
                            services,
                            buffers,
                            staged,
                            ..
                        } = &mut **params;
                        // phase-426 W3 — one set per node; every set is pumped,
                        // because `ros2 param list` addresses each node's own
                        // six and a set nobody polls times out.
                        //
                        // Issue 1270 -- all of them through ONE buffer pair.
                        // Issue 1271 -- a request that got no reply is logged
                        // inside, once per service; there is no error to drop.
                        if let Some(buffers) = buffers {
                            for set in services.iter_mut() {
                                handled += set.process(server, staged, buffers);
                            }
                        }
                    }
                }
                // phase-425 W3b — a `ros2 param set … use_sim_time true` arrives
                // through this path.
                s.note_param_services_ran(handled);
            }

            // Same treatment for lifecycle services — `ros2 lifecycle get`
            // must succeed even when no callbacks fired this tick.
            //
            // Issue 1587 — `process` also drains the state machine's
            // announcement queue onto `~/transition_event`, so a transition
            // triggered from application code between two spins (autostart is
            // the common one) reaches a watching supervisor here.
            // SAFETY: see the matching invariant on the later call site.
            #[cfg(feature = "lifecycle-services")]
            for lc in s.lifecycle.iter_mut() {
                let _ = unsafe { lc.state.process(&s.session, s.domain_id) };
            }
            // SAFETY: as at the mark.
            if let Some(m) = user_mark {
                // SAFETY: the lock is held; a pointer fresh from `s`.
                unsafe { m.release_via(&mut *s as *mut Self) };
            }

            // phase-474 I7 -- an idle spin is the natural slot for the queued
            // reports.
            s.flush_violation_reports();

            return SpinOnceResult::new();
        }

        // Phase 2.5: LET pre-sample (only when LogicalExecutionTime)
        //
        // Sample all subscription data into entry buffers BEFORE dispatching
        // any callbacks. This ensures all callbacks in this cycle see a
        // consistent snapshot of data from the same point in time.
        // Services are NOT pre-sampled (request-reply is sequential).
        if matches!(s.semantics, ExecutorSemantics::LogicalExecutionTime) {
            for (i, meta) in s.entries.iter().enumerate() {
                let Some(meta) = meta else { continue };
                if matches!(meta.kind, EntryKind::Subscription | EntryKind::Device)
                    && band_mask.test(i)
                    && !Self::slot_held(s.slot_tags, i)
                {
                    let data_ptr = unsafe { arena_ptr.add(meta.offset) };
                    unsafe { (meta.pre_sample)(data_ptr) };
                }
            }
        }

        // Phase 3: Dispatch (Phase 110.C — bucketed by SC.priority).
        //
        // Two ready-set families, each split across `Priority::COUNT`
        // buckets (Critical / Normal / BestEffort). Per-entry SC
        // `class` selects FIFO bitmap vs EDF heap; SC `priority`
        // selects the bucket within. Drain order:
        //   for each bucket in priority order (Critical first):
        //     drain EDF heap (deadline-priority), then FIFO bitmap
        //     (registration-order)
        // Default workloads — every entry on the auto-default Fifo SC
        // (Normal priority) — populate only `fifo[Normal]`, so
        // dispatch order is bit-identical to 110.B.b for those.
        const NB: usize = super::sched_context::Priority::COUNT;
        let mut result = SpinOnceResult::new();
        // TEMPORARY (phase-554 W3 slice C deletes it) -- a zero-node image's
        // waiting executor-level open (`open_pending_on_configured_name`).
        // `spin` and `spin_some` ran it already and returned its error; a bare
        // `spin_once` reaches it here and counts it, loudly.
        if s.primary_node_hook.is_some() && s.nodes.is_empty() {
            if let Err(e) = s.open_pending_on_configured_name() {
                nros_log::log_error!(
                    nros_log::get_logger("nros"),
                    "spin: an executor-level publisher waiting for this image's node \
                     (the /diagnostics reporter) could not be opened: {:?}",
                    e
                );
                result.setup_errors += 1;
                if first_error.is_none()
                    && let NodeError::Transport(t) = e
                {
                    *first_error = Some(t);
                }
            }
        }
        // The declared endpoint inventory's first-spin check, before any
        // callback can run. `spin`, `spin_some` and `spin_period` ran it
        // already and returned its error; a bare `spin_once` (and every C and
        // C++ spin, which come through here) gets it logged by
        // `seal_inventory` and counted, once.
        if s.inventory_seal.is_none() && s.seal_inventory().is_err() {
            result.setup_errors += 1;
        }
        // phase-509 P2 (RFC-0108 D2) -- the FIFO half is ordered by dispatch
        // level: a bucket's reserved level, or `1 + rank` inside `Normal`, the
        // rank being the one the entry's node was seeded with. Equal levels
        // keep registration order, so an image with one rank is unchanged.
        let mut fifo: super::ready_set::RankedFifoSet<{ MAX_CALLBACK_SLOTS }> =
            super::ready_set::RankedFifoSet::new();
        let mut edf: super::ready_set::BucketedEdfSet<NB, { MAX_CALLBACK_SLOTS }> =
            super::ready_set::BucketedEdfSet::new();
        let active_mask = bits | always_mask;

        // Phase 110.E — refill any Sporadic SC budgets at period
        // boundaries before deciding what to dispatch this cycle.
        // Refill is polled (not ISR-driven) — coarse but correct
        // upper-bound bandwidth limiter.
        // phase-359 W4 — was `#[cfg(feature = "std")]` with NO no_std arm, so
        // polled Sporadic budgets never refilled on embedded: they exhausted
        // once and stayed exhausted. That was a consequence of "no clock on
        // no_std", which is false whenever a `clock_us` hook is injected. Now it
        // runs on either flavour when a clock exists, and is skipped when none
        // does — identical to today's behaviour in that case.
        if let Some(now_us) = now_us_this_spin {
            let now_ms = now_us / 1000;
            // issue 0736 — REFILL only. This used to also charge the cycle's
            // `delta_us` as the per-SC consumption estimate ("worst-case
            // attribution", pending a higher-precision clock hook). That hook
            // landed, and the attribution was not merely coarse: `delta_us` is
            // the wall-clock gap between spins, not CPU the callbacks spent, so
            // wherever the gap exceeds the budget the SC is exhausted on every
            // spin regardless of what it ran. Consumption is charged from
            // measured callback runtime in `consume_dispatch_runtime_us`.
            for slot in s.sporadic_states.iter_mut().flatten() {
                let _ = slot.refill(now_ms);
            }
        }

        for i in 0..s.entries.len() {
            if !active_mask.test(i) {
                continue;
            }
            let sc_idx = s.sched_context_bindings[i].0 as usize;
            let sc_class_priority_deadline = s
                .sched_contexts
                .get(sc_idx)
                .and_then(|s| s.as_ref())
                .map(|sc| {
                    (
                        sc.class,
                        sc.priority.index(),
                        sc.deadline_us.get().map(|nz| nz.get()).unwrap_or(u32::MAX),
                    )
                });
            let (sc_class, bucket, deadline_us) = sc_class_priority_deadline.unwrap_or((
                super::sched_context::SchedClass::Fifo,
                super::sched_context::Priority::Normal.index(),
                u32::MAX,
            ));
            // Phase 110.E — Sporadic SC dispatch is suppressed when
            // its budget is exhausted. Atomic path (110.E.b PlatformTimer
            // refill) takes precedence when registered; polled path
            // (cycle-level delta_us attribution) handles the unregistered
            // case. Either way, exhausted budget skips dispatch.
            if matches!(sc_class, super::sched_context::SchedClass::Sporadic) {
                #[cfg(feature = "alloc")]
                let atomic_has_budget = s
                    .sporadic_atomic_states
                    .get(sc_idx)
                    .and_then(|s| s.as_ref())
                    .map(|(state, _)| state.has_budget());
                #[cfg(not(feature = "alloc"))]
                let atomic_has_budget: Option<bool> = None;
                let has_budget = match atomic_has_budget {
                    Some(b) => b,
                    None => s
                        .sporadic_states
                        .get(sc_idx)
                        .and_then(|s| s.as_ref())
                        .map(|s| s.budget_remaining_us > 0)
                        .unwrap_or(true),
                };
                if !has_budget {
                    // issue 0736 — keep the TIMER'S CLOCK honest even while the
                    // budget gates its dispatch.
                    //
                    // A timer's `elapsed_us` only advances inside
                    // `timer_try_process`, which is reached only when the entry
                    // is DISPATCHED, and each dispatch is handed just THIS
                    // cycle's `delta_us`. So every cycle skipped here was
                    // dropped from the timer's sense of time: it did not fire,
                    // it did not learn that its period had passed, and — because
                    // the overrun counter is driven by that same `elapsed_us` —
                    // it did not count the activation it missed.
                    //
                    // That is why the throttle was invisible. Measured on
                    // nuttx-arm/rust: ~238 activations lost against ~40
                    // reported, so five in six missed firings were unaccounted
                    // ANYWHERE. The sched task ran at a quarter of its declared rate
                    // and the only honest signal was the delivery count itself.
                    //
                    // Advancing the clock here does not dispatch anything and
                    // does not defeat the budget. It makes the entry's own
                    // accounting independent of whether the executor CHOSE to
                    // run it, which is the property every "did this meet its
                    // declaration?" question needs, and it lets the existing
                    // `Skip` policy count the backlog and the existing
                    // `timer-overrun-runtime` rule report it.
                    if let Some(meta) = s.entries[i].as_ref()
                        && matches!(meta.kind, EntryKind::Timer)
                    {
                        // SAFETY: a Timer entry's arena slot holds a
                        // `TimerEntry<F>`, whose leading layout IS
                        // `TimerHeader` — the same cast the overrun reporter
                        // one screen up already relies on.
                        let header =
                            unsafe { &mut *(arena_ptr.add(meta.offset) as *mut TimerHeader) };
                        // Issue 1321 — on the TIMER'S clock, not the
                        // executor's. This line read
                        // `header.elapsed_us += delta_us`, which is wall
                        // microseconds: for a `Ros` timer that advanced a
                        // simulated-time counter by wall time, so a paused
                        // `/clock` no longer paused the timer — the one
                        // property a ROS-time timer has. Unbounded, unlike
                        // 1321's park bound, because it can fire a callback
                        // that no clock step earned.
                        super::arena::timer_advance_without_dispatch(header, delta_us);
                    }
                    // issue 0736 — a budget skip used to be a bare `continue`,
                    // which is the silent-drop shape 0737 gated one layer out:
                    // the entry is simply not dispatched and nothing anywhere
                    // says so, so a permanently starved sched task is
                    // indistinguishable from an idle one. It took a hand-run
                    // 45 s image and a per-executor probe to learn that this
                    // line was skipping 96 % of one sched task's spins.
                    // The rolling window catches a budget that THROTTLES; the
                    // streak below catches one that starves outright. issue
                    // 0736 needed both: the measured case skipped ~3 spins in
                    // 4 without ever reaching a streak, so the sched task ran at a
                    // quarter of its declared rate in silence.
                    if let Some((skips, total)) = s
                        .sporadic_states
                        .get_mut(sc_idx)
                        .and_then(|st| st.as_mut())
                        .and_then(|st| st.take_budget_window())
                    {
                        nros_log::log_warn!(
                            nros_log::get_logger("nros"),
                            "sporadic budget throttled sched context {}: {} of the last {} dispatch opportunities were skipped for want of budget. The declared budget_us/period_us cannot sustain this sched task's callbacks on this target.",
                            sc_idx,
                            skips,
                            total
                        );
                    }
                    if let Some(streak) = s
                        .sporadic_states
                        .get_mut(sc_idx)
                        .and_then(|st| st.as_mut())
                        .and_then(|st| st.note_budget_skip())
                    {
                        nros_log::log_warn!(
                            nros_log::get_logger("nros"),
                            "sporadic budget exhausted for {} consecutive spins (sched context {}): its callbacks are not being dispatched. Either the callback runtime exceeds the declared budget_us per period_us, or the declaration is unsatisfiable on this target.",
                            streak,
                            sc_idx
                        );
                    }
                    continue;
                }
                // Phase 110.E.b follow-up — per-callback runtime
                // accounting (replaces this cycle-level attribution)
                // is applied at dispatch time below via
                // `consume_dispatch_runtime_us`. We only update the
                // polled-path `SporadicState` (no_std fallback) here
                // because the atomic path now records actual
                // wall-clock per-callback runtime. The
                // `delta_us` over-attribution that previously hit the
                // atomic state was a worst-case bandwidth limiter;
                // per-callback measurement is strictly tighter.
                #[cfg(not(feature = "alloc"))]
                {
                    let _ = sc_idx; // polled-state path lives in
                    // `sporadic_states`; this branch is a no-op when
                    // the atomic path is enabled.
                }
            }
            // Phase 110.G — TT window gate, orthogonal to class.
            // Skips dispatch when the SC has a TT window AND the
            // current monotonic time is outside it. Both gates apply
            // independently — a Sporadic SC with a TT window must
            // pass both.
            if s.major_frame_us > 0 {
                let sc_opt = s.sched_contexts.get(sc_idx).and_then(|s| s.as_ref());
                if let Some(sc) = sc_opt {
                    let off = sc.tt_window_offset_us.get().map(|nz| nz.get()).unwrap_or(0);
                    let dur = sc
                        .tt_window_duration_us
                        .get()
                        .map(|nz| nz.get())
                        .unwrap_or(0);
                    if dur > 0 {
                        // Compute current phase within the major
                        // frame using the accumulated `delta_us` clock
                        // (std-only precise; no_std uses `delta_us`
                        // approximation from spin cadence).
                        // phase-359 W4 — the shared read. The no_std arm used
                        // to be `now_us = delta_us`, i.e. a per-spin INTERVAL
                        // used as an absolute phase clock, which the comment
                        // above called an approximation. It is now the real
                        // clock when one is injected, and falls back to the old
                        // approximation only when none is.
                        let now_us = now_us_this_spin.unwrap_or(delta_us);
                        let phase = (now_us % s.major_frame_us as u64) as u32;
                        let in_window = if off + dur <= s.major_frame_us {
                            phase >= off && phase < off + dur
                        } else {
                            // Window wraps the major frame boundary.
                            let end = (off as u64 + dur as u64) % s.major_frame_us as u64;
                            phase >= off || (phase as u64) < end
                        };
                        if !in_window {
                            continue;
                        }
                    }
                }
            }
            let is_edf = matches!(sc_class, super::sched_context::SchedClass::Edf);
            let job = super::types::ActiveJob {
                sort_key: if is_edf { deadline_us } else { i as u32 },
                desc_idx: i as super::types::DescIdx,
            };
            if is_edf {
                let _ = edf.insert_into(bucket, job);
            } else {
                let rank = s.slot_tags.get(i).map_or(0, |t| t.rank);
                let level = super::sched_context::Priority::from_index(bucket).dispatch_level(rank);
                // phase-509 P6 / P9b item 2 -- the scan saw only this pass's
                // band, so nothing it queued is another band's.
                debug_assert!(
                    s.worker.registering_level != super::scheduler::NO_OWNING_LEVEL
                        || band.contains(level)
                );
                let _ = fifo.insert_at(level, job);
            }
        }
        // phase-509 P3 -- every slot this pass has already settled: queued
        // above, or held back by a gate (budget, window, worker). A slot in
        // it never joins the pass again, so each entry runs at most once per
        // pass (a timer's clock advances by one `delta_us` per pass, and a
        // callback that readies itself cannot hold the pass forever).
        let mut settled: SlotMask = active_mask;
        // phase-509 P3 -- the LET semantics dispatch the pass's snapshot,
        // sampled before any callback ran; nothing joins it mid-pass.
        // A trigger narrower than "any" (`One`, `AllOf`, a predicate) chose
        // this pass's work from the scan; it stays the scan's.
        let repick = !matches!(s.semantics, ExecutorSemantics::LogicalExecutionTime)
            && matches!(s.trigger, Trigger::Any | Trigger::Always);

        // SAFETY: each `desc_idx` we pop was set above only when the
        // corresponding `entries[i]` slot was `Some`; no Executor
        // mutation happens between that scan and this dispatch.
        let mut dispatch_one = |meta: &CallbackMeta,
                                desc_idx: usize,
                                arena_ptr: *mut u8,
                                delta_us: u64,
                                result: &mut SpinOnceResult| {
            // Phase 141.B.2 — capture T1 at subscription dispatch
            // entry. Probe pairs it with the most recent T0 from
            // `nros_rmw_runtime_wake_cb` (std + alloc variants)
            // and pushes T1 - T0 onto the ring buffer 141.C
            // drains. No-op when the probe feature is off or
            // no cycle reader is installed. Other entry kinds
            // (Service / Timer / GuardCondition) skip the probe
            // because the 141 acceptance is specifically
            // wake-to-subscription-dispatch latency.
            #[cfg(feature = "wake-latency-probe")]
            if matches!(meta.kind, EntryKind::Subscription) {
                super::wake_probe::on_dispatch();
            }
            let data_ptr = unsafe { arena_ptr.add(meta.offset) };
            // phase-8 — `desc_idx` is the entry slot index, threaded through so
            // the leaf hooks in `arena.rs` can name the callback they bracket.
            // `MAX_CALLBACK_SLOTS` is at most 256 (asserted in `crate::config`),
            // so the `as u8` cannot truncate a live slot.
            // phase-463 W7 — time the dispatch and attribute its publishes
            // (host `profile-mode` only). ONE call site for both builds, so no
            // second `unsafe` block; the binding is the only change an RTOS
            // image sees, and its loadable bytes measured identical (phase-463
            // W5 I3c, Zephyr cpp/talker).
            #[cfg(feature = "profile-mode")]
            super::profile::dispatch_begin(arena_ptr as usize, desc_idx);
            let processed = unsafe { (meta.try_process)(data_ptr, delta_us, desc_idx as u8) };
            #[cfg(feature = "profile-mode")]
            super::profile::dispatch_end(matches!(processed, Ok(true)));
            // #6328 -- whether the callback did work: a job for its counters.
            let did_work = matches!(processed, Ok(true));
            match processed {
                Ok(true) => match meta.kind {
                    EntryKind::Subscription => result.subscriptions_processed += 1,
                    EntryKind::Service
                    | EntryKind::ServiceClient
                    | EntryKind::ActionServer
                    | EntryKind::ActionClient => result.services_handled += 1,
                    EntryKind::Timer => result.timers_fired += 1,
                    EntryKind::GuardCondition | EntryKind::Device => {}
                },
                Ok(false) => {}
                Err(e) => {
                    // phase-427 — the first one is kept, the rest are counted.
                    // `stop_on_first_error` is what reads it; when nobody
                    // asked, the `Option` is a local the optimiser drops.
                    if first_error.is_none() {
                        *first_error = Some(e);
                    }
                    match meta.kind {
                        EntryKind::Subscription => result.subscription_errors += 1,
                        EntryKind::Service
                        | EntryKind::ServiceClient
                        | EntryKind::ActionServer
                        | EntryKind::ActionClient => result.service_errors += 1,
                        EntryKind::Timer | EntryKind::GuardCondition | EntryKind::Device => {}
                    }
                }
            }
            did_work
        };

        // Phase 110.E.b follow-up — per-callback runtime accounting
        // for Sporadic SCs. Wall-clock-measure each dispatch and
        // consume the elapsed microseconds from the bound SC's
        // atomic budget. This replaces the cycle-level over-
        // attribution that previously charged the FULL `delta_us`
        // against every Sporadic SC regardless of which entries
        // actually fired — accurate per-callback measurement is the
        // shape the design doc's per-callback runtime acceptance
        // calls out.
        //
        // phase-359 W10 — this was `feature = "std"`-gated, because it "needs a
        // `core::time::Instant`-equivalent monotonic clock ... until a
        // board-side monotonic-microsecond accessor lands". That accessor
        // landed: `now_us()` reads the platform monotonic counter on every
        // flavour. So per-callback sporadic accounting is no longer something
        // only a hosted build gets, and the no_std fallback to polled
        // `SporadicState` cycle deltas is no longer the only option on target.
        let consume_dispatch_runtime_us =
            |desc_idx: usize,
             elapsed_us: u32,
             sched_context_bindings: &[super::sched_context::SchedContextId],
             sched_contexts: &[Option<super::sched_context::SchedContext>],
             sporadic_states: &mut [Option<super::sched_context::SporadicState>],
             alive_slots: &mut [super::monitor::AliveSlot],
             #[cfg(feature = "alloc")] sporadic_atomic_states: &[Option<(
                portable_atomic_util::Arc<super::sched_context::AtomicSporadicState>,
                OpaqueTimerHandle,
            )>]| {
                let sc_idx = sched_context_bindings[desc_idx].0 as usize;
                // Alive supervision counts EVERY dispatch, before the class
                // gate below: a Fifo or time-triggered context can fall
                // silent exactly as a sporadic one can, and the rule that
                // notices must not be scoped to the class that happens to
                // carry a budget.
                if let Some(slot) = alive_slots.get_mut(sc_idx) {
                    slot.dispatches = slot.dispatches.wrapping_add(1);
                }
                let sc_class = sched_contexts
                    .get(sc_idx)
                    .and_then(|s| s.as_ref())
                    .map(|sc| sc.class)
                    .unwrap_or(super::sched_context::SchedClass::Fifo);
                if !matches!(sc_class, super::sched_context::SchedClass::Sporadic) {
                    return;
                }
                #[cfg(feature = "alloc")]
                if let Some((state, _)) =
                    sporadic_atomic_states.get(sc_idx).and_then(|s| s.as_ref())
                {
                    state.consume(elapsed_us);
                    // Unconditional, unlike the overrun record below: the
                    // budget is sized FROM this number, so it has to exist
                    // before the budget is right rather than only after it
                    // is wrong.
                    state.record_exec(elapsed_us);
                    // Phase 110.E.b — overrun detection. Cooperative
                    // single-thread can't preempt a runaway callback,
                    // so post-dispatch wall-clock comparison delivers
                    // the same observable signal as the design's
                    // oneshot-IRQ-and-cancel pattern, without needing
                    // a separate timer per SC. `budget_capacity_us` is
                    // the per-period budget the SC was sized against;
                    // any callback exceeding that has run past its
                    // bandwidth allotment.
                    if elapsed_us > state.budget_capacity_us {
                        state.record_overrun(elapsed_us - state.budget_capacity_us);
                    }
                }
                // issue 0736 — the POLLED state is charged unconditionally,
                // and it is the one that matters: `has_budget` prefers the
                // atomic state only when a refill timer was registered, which
                // no board or entry does. Before this, the alloc arm charged a
                // state nothing populated and the no_std arm discarded the
                // measurement outright (`let _ = (sc_idx, elapsed_us)`), so no
                // shipped image recorded per-callback runtime anywhere — while
                // the comment above claimed it did.
                if let Some(state) = sporadic_states.get_mut(sc_idx).and_then(|s| s.as_mut()) {
                    state.consume(elapsed_us);
                }
            };

        // W3b.5 — post-dispatch contract checks. `lat_active` gates the
        // per-dispatch publish-count snapshot (attribution of dispatch
        // elapsed time to monitored publishers whose counter advanced);
        // `dl_active` gates elapsed measurement for deadline actions. The third
        // term used to be `cfg!(feature = "std")` — "std measures anyway for
        // the sporadic path" — which made a COMPILE-TIME flavour stand in for
        // "is there a clock". It is now the runtime question it always was.
        let mon_table = s.monitor_table;
        let lat_active = mon_table.iter().any(|m| m.max_latency_ms > 0);
        let dl_active = s.sched_contexts.iter().flatten().any(|sc| {
            sc.deadline_us.is_some()
                && !matches!(
                    sc.deadline_action,
                    super::sched_context::DeadlineAction::Ignore
                )
        });
        let mon_clock = s.clock_us_fn;
        // phase10-B3 -- the route rule needs the clock and the publish-count
        // snapshot, and nothing else; without a clock it judges nothing.
        let route_on = mon_clock.is_some() && super::monitor::route_active(mon_table);
        // phase-503 -- a late supervised route reacts at completion too; not
        // before the monitors are armed (phase-474 I2), as after the park.
        let route_hook = s.reaction_hook.filter(|_| s.violations.counts.armed);
        let counts_on = lat_active || route_on;
        // phase-359 W4 — one predicate, no cfg block. `cfg!` is an expression,
        // so the flavour difference stays a value instead of a branch: std
        // measures unconditionally because the sporadic runtime accounting
        // below (itself std-only) consumes the result, which is exactly what
        // the comment above described and what the four-arm sites encoded.
        let measure_us = counts_on || dl_active || mon_clock.is_some();
        // phase-359 W4 — ONE hoisted µs reader for the per-dispatch latency
        // measurement below. Hoisted because `now_us()` takes `&mut self` and
        // the dispatch loop already holds borrows; the std arm copies the epoch
        // (a `Copy` `Instant`) so reading inside the loop touches no `self`.
        // This is the last cfg pair in the timing path: the two call sites it
        // serves each had FOUR arms (start + elapsed, per flavour).
        let read_us = move || mon_clock.map(|c| c()).unwrap_or(0);
        // Deferred deadline-miss violations (the loop body holds an
        // immutable borrow of `s.entries`, so the ring is fed after).
        let mut deadline_misses: heapless::Vec<
            super::monitor::Violation,
            { super::monitor::MAX_VIOLATIONS },
        > = heapless::Vec::new();
        // SCs whose remaining callbacks this cycle are skipped
        // (`DeadlineAction::Skip`) — bitmask over SC slots.
        let mut skipped_scs: u64 = 0;

        // For each priority bucket (Critical → Normal → BestEffort),
        // drain EDF first then FIFO so an EDF callback in this bucket
        // beats a FIFO peer at the same priority, but no lower-priority
        // entry runs while a higher-priority bucket has work pending.
        // Strict static priority across buckets; non-preemptive within
        // an in-flight callback (see Phase 110.D).
        // phase-509 P3 (RFC-0108 D2) -- one pick at a time. Each pick is the
        // most urgent queued job (bucket by bucket: EDF heap, then the ranked
        // FIFO's levels), and after each callback the ready set is merged
        // with what became ready while it ran, so an urgent callback made
        // ready by a less urgent one runs before the rest of the pass. Was a
        // drain of the scan's snapshot, bucket by bucket.
        loop {
            let mut next = None;
            for bucket in 0..NB {
                if let Some(job) = edf.pop_from(bucket) {
                    next = Some(job);
                    break;
                }
                let (level_lo, level_hi) =
                    super::sched_context::Priority::from_index(bucket).level_range();
                if let Some(job) = fifo.pop_in(level_lo, level_hi) {
                    next = Some(job);
                    break;
                }
            }
            let Some(job) = next else { break };
            let i = job.desc_idx as usize;
            let sc_idx = s.sched_context_bindings[i].0 as usize;
            if sc_idx < 64 && skipped_scs & (1u64 << sc_idx) != 0 {
                continue; // W3b.5 DeadlineAction::Skip containment
            }
            if let Some(meta) = s.entries[i]
                && !Self::slot_held(s.slot_tags, i)
            {
                let counts_before = snapshot_pub_counts(mon_table, counts_on);
                // Measured only when a consumer wants it, matching the
                // no_std arm this replaces — the std arm used to measure
                // unconditionally.
                let start_us = measure_us.then(read_us);
                let took_before = result.subscriptions_processed;
                Self::begin_dispatch(s.slot_tags, i);
                // phase-509 P9b item 2 (RFC-0108 "As built in P9b") -- the
                // callback window. With a lock that can tell threads apart,
                // a shared or band pass gives it for the callback, so a more
                // urgent worker (or an FFI caller) reaches the executor
                // while this callback runs. What crosses the window is a
                // copy of the entry's meta and its pinned arena address; the
                // running mark (`begin_dispatch`) keeps every other pass off
                // the entry and defers its release, and `rec` names this
                // thread as the one running it. `s` is derived again after.
                let mut rec = super::exec_lock::Running {
                    slot: i,
                    thread: window_thread,
                    next: core::ptr::null_mut(),
                };
                // #6379 -- link, then window; see the timer sweep above.
                // SAFETY: the pass holds the lock; `s` is not used again
                // until it is derived afresh below.
                let link = window_lock.map(|_| unsafe { Self::link_window(this, &mut rec) });
                let window = window_lock.map(super::exec_lock::Window::open);
                let timer_pre = Self::timer_steady_state(&meta, arena_ptr);
                let did_work = dispatch_one(&meta, i, arena_ptr, delta_us, &mut result);
                let end_us = start_us.map(|_| read_us());
                drop(window);
                drop(link);
                // RFC-0108 D9 (issue 2675) -- derived again after EVERY
                // callback, windowed or not (see the timer sweep above).
                // SAFETY: the lock (if any) is held again; nothing borrowed
                // from the executor before the callback is used after it.
                s = unsafe { &mut *this };
                let elapsed_us: Option<u32> = start_us
                    .zip(end_us)
                    .map(|(t0, t1)| t1.saturating_sub(t0))
                    .map(|d| d.min(u32::MAX as u64) as u32);
                // phase10-B3 -- a subscription dispatch takes its sample
                // first, so the dispatch start is the take.
                if route_on && let (Some(t0), Some(t1)) = (start_us, end_us) {
                    if result.subscriptions_processed != took_before {
                        super::monitor::route_take(mon_table, i, t0);
                    }
                    super::monitor::route_judge(
                        mon_table,
                        &counts_before,
                        t1,
                        |row, v, record, react| {
                            if react {
                                call_route_reaction(route_hook, mon_table, row, &v, t1);
                            }
                            if record {
                                let _ = deadline_misses.push(v);
                            }
                        },
                    );
                }
                if let Some(elapsed_us) = elapsed_us {
                    consume_dispatch_runtime_us(
                        i,
                        elapsed_us,
                        &s.sched_context_bindings[..],
                        &s.sched_contexts[..],
                        &mut s.sporadic_states[..],
                        &mut s.alive_slots[..],
                        #[cfg(feature = "alloc")]
                        &s.sporadic_atomic_states[..],
                    );
                }
                if let Some(elapsed_us) = elapsed_us {
                    attribute_latency(mon_table, lat_active, &counts_before, elapsed_us);
                }
                // #6636 -- the `min_rate` gap rule judges each publish at the
                // end of the dispatch that made it. Only with a real clock: a
                // build without one reads every instant as 0.
                if let (Some(end_us), Some(_)) = (end_us, mon_clock) {
                    let violations = &mut s.violations;
                    super::monitor::stamp_publishes(
                        mon_table,
                        &mut s.monitor_states,
                        end_us,
                        |v| violations.record(v),
                    );
                }
                // #6572 -- the deadline is judged on the job's RESPONSE (end
                // less release), not its execution; #6328 -- and recorded in
                // its counters. The span counts only with a real clock: with
                // none, `read_us` answers 0 and a (0, 0) span would read as a
                // zero response, the most optimistic value there is.
                let span = start_us.zip(end_us).filter(|_| mon_clock.is_some());
                let release = Self::timer_release_us(timer_pre, delta_us, now_us_this_spin);
                s.finish_job(
                    i,
                    did_work,
                    span,
                    release,
                    &mut deadline_misses,
                    &mut skipped_scs,
                );
                s.finish_dispatch(i);
            }
            if repick {
                s.merge_mid_pass(&mut fifo, &mut edf, &mut settled, arena_ptr, band_mask);
            }
        }

        // W3b.5 — feed deferred deadline misses into the violation ring.
        for v in deadline_misses {
            s.violations.record(v);
        }
        // phase-509 P9b item 2 -- the rules and the executor-wide chores
        // below are the executor's own worker's. Issue 2020 -- the band's
        // own components' ticks are the band's.
        if is_band_pass {
            // SAFETY: the pass's contract; `s` is not used after it.
            unsafe { Self::tick_components(this, Some(level)) };
            return result;
        }

        // Issue 0505 — same ring, same cycle. This runs AFTER dispatch,
        // unlike the windowed rate/age/latency rules at the top of the
        // spin: the activations it reports were dropped by the dispatch
        // that just happened, and a sched task that is stalling should not have
        // to wait for the next spin to say so.
        s.check_timer_overruns();
        s.check_release_jitter_rule();
        s.check_stack_headroom_rule();
        s.check_alive_supervision();
        // phase-474 I7 -- the queued /diagnostics reports, after this spin's
        // dispatches and rules, when the next timer leaves room for them.
        s.flush_violation_reports();
        // phase-474 I1 -- the opt-in drain-and-report hook, after every rule of
        // this spin has had its say.
        s.violations.drain_and_report();

        let mut user_rec = super::exec_lock::Running {
            slot: super::exec_lock::NOT_A_SLOT,
            thread: 0,
            next: core::ptr::null_mut(),
        };
        // #5771 -- the parameter and lifecycle callbacks below run with
        // the lock held and no window, so mark this thread as in user
        // code: an in-callback refusal asked from inside one must hold on
        // the band road too, where no `in_dispatch` flag is set.
        // #6379 -- a guard: unlinked on every exit, an unwind too. Marked
        // through `this`, the pass's root pointer, and `s` derived afresh
        // after: the guard's stored pointer then outlives every later use
        // of `s`, so the unlink an unwind runs writes through a pointer no
        // reference has invalidated. The normal path releases through `s`.
        // SAFETY: the pass holds the lock across the region; `user_rec`
        // outlives the mark; `s` is not used between the two lines.
        let user_mark = unsafe { Self::mark_user_code(this, &mut user_rec) };
        s = unsafe { &mut *this };

        // Process parameter services (outside the arena)
        #[cfg(feature = "param-store")]
        #[allow(unused_mut)] // only the services add to it
        let mut handled = 0usize;
        #[cfg(feature = "param-services")]
        if let Some(params) = &mut s.params {
            {
                let crate::param_store::ParamState {
                    server,
                    services,
                    buffers,
                    staged,
                    ..
                } = &mut **params;
                // phase-426 W3 -- one set per node; see the sibling site above,
                // including why nothing here can discard an error (1270/1271).
                if let Some(buffers) = buffers {
                    for set in services.iter_mut() {
                        let n = set.process(server, staged, buffers);
                        result.services_handled += n;
                        handled += n;
                    }
                }
            }
        }
        #[cfg(feature = "param-store")]
        s.note_param_services_ran(handled);

        // Process lifecycle services (outside the arena).
        //
        // SAFETY: `change_state` dispatches a user-supplied C callback through a
        // raw function pointer stored in `LifecyclePollingNodeCtx`. The caller
        // of `register_lifecycle_services` guarantees the callback/context pair
        // stays live for as long as the executor (see that method's docs).
        #[cfg(feature = "lifecycle-services")]
        for lc in s.lifecycle.iter_mut() {
            if let Ok(n) = unsafe { lc.state.process(&s.session, s.domain_id) } {
                result.services_handled += n;
            }
        }
        // SAFETY: as at the mark.
        if let Some(m) = user_mark {
            // SAFETY: the lock is held; a pointer fresh from `s`.
            unsafe { m.release_via(&mut *s as *mut Self) };
        }

        // Phase 258 (Track 2, 2a) — executor-owned component tick pass.
        // Mirrors `ExecutorNodeRuntime::run_ticks`: after the transport +
        // callbacks have been pumped, drive each enrolled component's `tick`
        // (service-client/action poll, etc.). `exec_ctx` hands the component
        // the whole executor as a raw `*mut Executor` so its tick can
        // reborrow it (the same disjoint-field raw-ptr pattern run_ticks
        // uses). Index-iterate over `Copy` slots so no borrow of
        // `s.component_slots` is held while `tick` runs (which aliases
        // `self` through `exec_ctx`).
        //
        // #6586 -- credit what this pass took to the silence windows now,
        // not at the next pass's check, which with the stream stopped is a
        // whole window later.
        s.credit_silence_evidence();

        // Issue 2020 -- only the components this pass's level owns.
        // SAFETY: the pass's contract; `s` is not used after the call.
        unsafe { Self::tick_components(this, None) };

        result
    }

    /// Phase 258 (Track 2, 2a) -- the component tick pass at the tail of a
    /// pass: each enrolled component's `tick` (service-client polls,
    /// action-server completion and feedback), with the whole executor as
    /// `exec_ctx`. Issue 2020 -- only the components the pass's level owns
    /// ([`Self::pass_ticks_owner`]): `band_level` is a band pass's level,
    /// `None` for the executor's own worker.
    ///
    /// The lock stays held across every tick, as it always was: a component
    /// is ticked by one level's thread only, and never by two at once.
    ///
    /// # Safety
    /// As [`Self::pass`], called with the lock held (when installed) and no
    /// reference to the executor live in the caller.
    unsafe fn tick_components(this: *mut Self, band_level: Option<u8>) {
        let exec_ctx = this as *mut core::ffi::c_void;
        let mut i = 0;
        loop {
            // SAFETY: re-derived after each tick, which aliases the executor
            // through `exec_ctx`; the slot is copied out, so no borrow of
            // `component_slots` is outstanding during the call.
            let s: &Self = unsafe { &*this };
            let Some(slot) = s.component_slots.get(i).copied() else {
                break;
            };
            i += 1;
            let owner = (slot.level != super::scheduler::NO_OWNING_LEVEL).then_some(slot.level);
            if !s.pass_ticks_owner(band_level, owner) {
                continue;
            }
            // SAFETY: `slot.state` is the leaked cell the matching `tick`
            // expects (enrolled via `enroll_component`); `exec_ctx` is a live
            // `*mut Executor`.
            // #5771 -- a tick is user code the pass runs holding the lock;
            // mark this thread as in it (see `mark_user_code`).
            let mut user_rec = super::exec_lock::Running {
                slot: super::exec_lock::NOT_A_SLOT,
                thread: 0,
                next: core::ptr::null_mut(),
            };
            // SAFETY: the pass holds the lock; `user_rec` outlives the mark,
            // and `s` is not used again before it is re-derived.
            let user_mark = unsafe { Self::mark_user_code(this, &mut user_rec) };
            unsafe { (slot.tick)(slot.state, exec_ctx) };
            // The lock is held throughout a tick: unlink (on an unwind out
            // of the tick, the guard's drop does it).
            drop(user_mark);
        }
    }

    /// The executor's own worker's prelude to a pass: everything
    /// `spin_once` did before its readiness scan. Returns the pass's clock
    /// read and the elapsed time its timers are credited.
    /// # Safety
    /// As [`Self::pass`]; `window_lock` is the pass's (`None` for an owned
    /// pass), and with it the calling thread holds the lock exactly once.
    unsafe fn owned_prelude(
        this: *mut Self,
        window_lock: Option<super::exec_lock::ExecLock>,
        timeout: core::time::Duration,
    ) -> (Option<u64>, u64) {
        // SAFETY: the caller's contract; re-derived after every window.
        #[allow(unused_mut)]
        let mut s: &mut Self = unsafe { &mut *this };
        // phase-509 P7 (RFC-0108 D8.2) -- this level is alive: it reached a
        // spin. A level stuck in a callback stops checking in, which is what
        // the image's watchdog feed (`take_every_level_alive`) waits on.
        let now = s.now_us();
        super::level_liveness::LEVELS.check_in(s.worker.level, now);
        // phase-436 W2 (issue 1193) — the budget is carried in MICROSECONDS.
        // This was `as_millis()`, which truncates: `from_micros(500)` became
        // `0`, and a zero timeout selects the non-blocking path — so a
        // sub-millisecond `spin()` was a 100 % CPU loop with no warning. The
        // conversion to whatever the platform primitive accepts happens once,
        // at the park, and rounds UP. The budget itself is `grid_budget_us`
        // below (phase-474 I11).

        // phase-425 W3b — bring the `/clock` subscription in line with
        // `use_sim_time`. One bool comparison in the settled case; the work only
        // happens on a transition, or while a request is waiting for its first
        // node to exist.
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        {
            #[cfg(feature = "param-store")]
            s.settle_builder_reserved_parameters();
            s.reconcile_ros_time_source();
        }

        // phase-426 W3 — attach the six parameter services to any node that
        // does not have them yet. Same reason as the reconcile above: the
        // request routinely arrives before there is a node to publish under
        // (`nros::main!` emits `apply_param_services` ahead of its per-node
        // `register` calls, by design). One length comparison once settled.
        //
        // Issue 1271 -- a failure is LOGGED, once, rather than discarded. On
        // Cyclone this fails on every spin with `Transport(Unsupported)`
        // (issue 1268), and with the result dropped "this node has no
        // parameter services" was a fact nothing on the image stated.
        #[cfg(feature = "param-services")]
        if s.parameter_services_pending()
            && let Err(e) = s.reconcile_parameter_services()
        {
            s.report_parameter_service_reconcile_failure(e);
        }

        // phase-556 W13 -- every node's `/rosout` writer, created on the spin
        // after the node (a node table scan once settled), then the queue
        // pumped into them. Both out of line: the pump's frame holds one `Log`
        // and one encode buffer, which `spin_once`'s frame must not carry on
        // every spin (issue 0756's rule). Entered only when there is work.
        #[cfg(feature = "rosout")]
        {
            if s.rosout_pending() {
                s.reconcile_rosout();
            }
            if crate::rosout::has_work() {
                s.pump_rosout();
            }
        }

        // Release jitter, measured HERE rather than in `spin_period`, because
        // this is the function every driver goes through.
        //
        // The first version instrumented `spin_period` only, and that was the
        // same mistake issue 0736 records one layer down: a measurement placed
        // on a path no shipped image takes. `nros-cpp`'s sched task trampoline paces
        // itself with a `spin_once` loop at `spin_period_us` (see its
        // `run_components` docs, step 4), so `spin_period` is not what the C++
        // entry -- and therefore not what the Zephyr lane -- actually calls.
        // The field recorded zero forever while claiming to measure cadence.
        //
        // `timeout` is the caller's intended pacing quantum: `spin_period`
        // passes its period, and the generated entries pass 10 ms. phase-474
        // I11 -- with no declared cadence it is the period of an absolute
        // release grid, and the park budget is the time to the next grid
        // point (see `record_release_jitter`); the release is judged after the
        // park, against the grid (`record_grid_release`). A zero timeout means
        // "poll, no cadence claimed", so it is neither judged nor gridded.
        let grid_budget_us = s.record_release_jitter(timeout);

        // issue 0900 — one-shot advisory when the arena is far larger than what
        // registered. First spin rather than "end of registration", because
        // there is no such point: an app may register lazily.
        super::arena::maybe_report_arena_headroom(s.arena_used, s.arena.len());

        // phase-412 -- the same moment, recorded where a board with no log sink
        // can still be asked. Reaching this stage is the positive result the
        // advisory above cannot deliver on the island: registration completed.
        crate::boot_report::checkpoint(crate::boot_report::Stage::FirstSpin);

        // Phase 110.0 — the backend's next internal-event deadline (lease
        // keepalive, heartbeat, ACK-NACK timeout, ...). Default backend impl
        // returns `None`, so this contributes nothing unless the active
        // backend opts in.
        //
        // phase-436 W6 — a CANDIDATE now, not a pre-cap. Folding it into the
        // budget here meant a park the session won was attributed to
        // `CallerBudget`, so the one number that explains a wake named the
        // wrong source.
        let session_us = s
            .session
            .next_deadline_ms()
            .map(|next| (next as u64).saturating_mul(1000));

        // phase-436 W1 (issue 1192) — and by the next TIMER deadline, which is
        // the one class of deadline the executor itself owns. Before this the
        // park was bounded by the caller's budget narrowed only by the
        // BACKEND's next event, so ~~`spin_default`~~'s 50 ms slept straight past
        // a registered 10 ms timer.
        //
        // Attribution is recorded here rather than derived later: this is the
        // only point where the losing candidates are still in hand.
        let (park_bound_us, park_source) =
            s.next_wake_bound_attributed_us(grid_budget_us, session_us);
        s.worker.last_park_bound_us = park_bound_us;
        s.worker.last_park_source = park_source;
        // phase-436 W2 (issue 1193) — round UP to what the primitive can
        // express. The old `as_millis()` truncated, so a sub-millisecond
        // request became a zero park: the non-blocking path, a busy loop.
        let park_achieved_us = s.round_park_up_us(park_bound_us);
        s.worker.last_park_achieved_us = park_achieved_us;

        // phase-436 W6 — a port that installed a park primitive does its
        // waiting HERE, on the bound every source agreed on, and the transport
        // is then drained non-blockingly.
        //
        // This is the path bare metal needs: a `ParkUntilFn` can arm a
        // timer compare before `wfi`, which `sleep(duration)` cannot express —
        // and `nros-baremetal-common` notes that `wfi` with no pending
        // interrupt deadlocks, so arming first is not optional there.
        //
        // Additive by construction: with no primitive installed this is a
        // no-op and every existing port keeps the behaviour it has.
        // phase-436 — park only when something can END the park early. A
        // park ends on the bound or on the wake object; with a poll-only
        // backend (XRCE), or a session whose wake callback is gone, nothing
        // signals that object, so the park would be a blind sleep and data
        // arriving mid-park would wait out the whole bound — the Phase
        // 127.C.4 stall (a reliable stream whose ACK lands in a session nobody
        // drives). Those executors wait on the wake object below, on the short
        // entry budget (`entry_spin_budget`).
        let park_can_be_woken = s.park_can_be_woken();

        // phase-521 W3 (RFC-0113 D3) -- a session whose readiness is a
        // WAITABLE handle (a socket on POSIX / NuttX) is parked on: the port
        // multiplexes the handles with this executor's own wake object, so
        // data arriving ends the park and a guard trigger still does too. The
        // sched task then drains its sessions non-blockingly below, instead of
        // blocking inside the transport's `recv` (and slicing that wait for
        // a guard condition, phase-436 D5). A port that cannot wait on handles
        // answers `None` and the wait below is the one it always had.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        let handle_parked = if park_achieved_us > 0 {
            let mut handles = [0i32; MAX_WAITABLE_HANDLES];
            let n = s.waitable_handles(&mut handles);
            match s.node_wake.as_ref() {
                Some(wake) if n > 0 => {
                    let wake: *const super::node_wake::NodeWake = &**wake;
                    let _window = window_lock.map(super::exec_lock::Window::open);
                    // SAFETY: the wake object is the executor's (`Arc`, set at
                    // open and never replaced), so it outlives the window.
                    unsafe { &*wake }
                        .park_handles_us(&handles[..n], park_achieved_us)
                        .is_some()
                }
                _ => false,
            }
        } else {
            false
        };
        #[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
        let handle_parked = false;
        // SAFETY: the lock is held again (the window, if any, has closed).
        s = unsafe { &mut *this };

        // phase-509 P9b item 3 -- a shared pass parks with the lock released
        // (a window), so the band workers run while the executor's own
        // worker waits. Nothing borrowed from the executor crosses it.
        let mut yielded = false;
        let parked = handle_parked
            || match s.worker.park_primitive {
                Some((park, ctx)) if park_achieved_us > 0 && park_can_be_woken => {
                    let _window = window_lock.map(super::exec_lock::Window::open);
                    // SAFETY: `park` and `ctx` were supplied together by the port
                    // through `set_park_primitive` and outlive the executor by its
                    // contract.
                    //
                    // phase-436 — a negative answer is "cannot park": the ABI's
                    // own contract, and what a Rust-implemented port's trait
                    // default returns at once. Counting that as a park would
                    // drop the drain below to non-blocking and spin hot, so the
                    // spin falls back to the wait it would have had uninstalled.
                    let rc = unsafe { park(ctx, park_achieved_us) };
                    yielded = rc == PARK_YIELDED;
                    rc >= 0
                }
                _ => false,
            };
        // SAFETY: the lock is held again (the window, if any, has closed).
        s = unsafe { &mut *this };
        // phase-521 W8 (c) -- a YIELDED slot did not wait: its framework runs
        // this sched task again at the bound or on an arrival, so the pass returns.
        // Not while a wake is already pending, though: then the work is here
        // now, and the answer counts as a park that ended at once.
        #[cfg(feature = "alloc")]
        let pending = s.wake_flag.load(portable_atomic::Ordering::SeqCst);
        #[cfg(not(feature = "alloc"))]
        let pending = false;
        s.worker.park_yielded = yielded && !pending;

        // Having already waited, the transport drain must not block again —
        // otherwise the park and the drive would sum, and the cadence would be
        // up to twice what was asked. Same trap as passing a period to
        // `spin_once` instead of declaring it (#648).
        let timeout_ms = if parked {
            0
        } else {
            (park_achieved_us / 1000).min(i32::MAX as u64) as i32
        };

        // Wall-clock-accurate timer accumulation. Measure real time
        // since the previous `spin_once` exited (or, on the first call,
        // since `drive_io` started). Two failure modes the requested
        // `timeout_ms` doesn't capture:
        //  1. `drive_io` returns early — e.g. zenoh-pico's condvar wakes
        //     on data arrival, well under 1 ms.
        //  2. The caller spends time outside `spin_once` (explicit sleep,
        //     ROS-2 cooperative scheduling, etc.) and that time should
        //     still count toward timers.
        // Crediting the requested timeout to timers in either case ticks
        // them faster than wall-clock — observed as a 30 Hz control loop
        // overshooting to >200 Hz under sustained traffic. Carry the
        // sub-ms remainder across calls so precision is preserved.
        // phase-359 W4 — the spin-ENTRY read, one spelling. Kept distinct from
        // the post-IO read below because the first spin's delta is measured from
        // entry; collapsing them would make that delta 0 on the first call only.
        let spin_start_us = s.now_us();

        // phase-474 I2 -- arm the monitors when the policy says start-up is over,
        // before any rule of this spin can judge.
        s.update_monitor_arming(spin_start_us);
        // phase-462 W4 -- and switch to the requested mode's tables, before
        // any rule of this spin judges by them.
        s.update_mode(spin_start_us);

        // RFC-0052 W3b.4 — contract monitors tick once per spin (window
        // logic inside; single branch when the baked table is empty).
        s.run_contract_monitors();

        // Phase 104.C.6 — shared executor wake. Swap-and-clear the
        // wake flag; if it was set before this `spin_once` entered,
        // skip the blocking wait on the primary session and poll
        // every session non-blockingly. Lets a wake signal from any
        // thread (or, post-104.C.6.b, any backend's vtable hook)
        // pre-empt whichever session the executor would otherwise
        // sleep on. Cost on the no-wake path is one atomic swap.
        // phase-359 W10 — ONE swap, at `alloc` scope.
        //
        // This was `#[cfg(feature = "std")]` while the alloc wait arm did its
        // own swap further down. Merging the two arms made that two swaps of
        // one flag per spin, the first consuming what the second tested, so the
        // arm would have read `was_woken == false` forever. Deleting the outer
        // one instead broke a different thing: `wake_flag` is `alloc`-gated and
        // "spin_once consumes the wake flag" is an invariant of every alloc
        // build, but the merged arm only runs with `rmw-cffi` — so a
        // `std`-without-`rmw-cffi` build stopped clearing it, which
        // `test_wake_cleared_each_spin` catches. It belongs here, at the scope
        // of the field it reads.
        #[cfg(feature = "alloc")]
        #[allow(unused_variables)]
        let was_woken = s.wake_flag.swap(false, portable_atomic::Ordering::SeqCst);

        // Phase 124.B.4 — condvar-blocked wait.
        //
        // RT contract:
        //  * cv.wait_timeout_while: bounded by `timeout_ms`.
        //    Predicate is O(1) — one atomic swap + Instant::now.
        //    No allocation. PI-mutex consideration: wake_mu held
        //    only during predicate check (microseconds);
        //    contended worst-case = notify_all execution time
        //    (~10s of µs).
        //  * Backend's `set_wake_callback`-installed cb is called
        //    on async data arrival from its transport-notify path
        //    (worker thread, ISR-safe variant via 124.B.7). The
        //    runtime cb writes wake_flag + signals wake_cv,
        //    unblocking this loop sub-poll-period.
        //  * Poll-only backends (XRCE, bare-metal) leave the slot
        //    NULL; the cv wait still fires on its deadline, then
        //    drive_io(0) drains whatever the backend's internal
        //    poll has buffered. Equivalent to their pre-124
        //    behaviour minus the blocking wait inside drive_io.
        //
        // Lost-wakeup safe: SeqCst flag write happens-before
        // notify, and the waiter checks the flag under wake_mu in
        // the predicate. If wake fires between drain and cv.wait
        // entry, the predicate sees flag=true on first eval and
        // exits immediately.
        // Phase 130.4 — only sleep in the wake wait when a backend actually
        // installed `set_wake_callback`. Poll-only backends (XRCE) leave the
        // vtable slot NULL → `has_async_wake == false` →
        // drive_io for the caller's full timeout instead of sleeping in a
        // never-signaled wait that starves reliable retransmission (Phase
        // 127.C.4 root cause: the server's `send_response` flushes 100 ms once,
        // then a blind `wait_ms(100)` sleeps with zero session activity, so the
        // agent's ACK arrives into a stalled session and reliable redelivery
        // never fires).
        //
        // Phase 248 (C2) — which primitive is a RUNTIME choice from the
        // platform vtable's wake probe, not a compile-time per-RTOS `cfg`:
        // `node_wake.is_some()` means `nros_platform_wake_*` is linked and
        // `nros_rmw_runtime_wake_cb` signals it on transport arrival.
        // phase-359 W10 — ONE arm. This was a `std` arm and an `alloc` arm with
        // the same body: block on the platform wake primitive when a backend
        // installed the callback and nothing has woken us yet, else drive the
        // transport for the caller's full timeout. They stopped differing when
        // the condvar fallback was deleted — the std arm's `else` branch had
        // already become "drive for the full timeout", which is what the alloc
        // arm always did — so keeping two was keeping a fork that agreed.
        // phase-417 W4.e — the FIRST arm is what the swap-and-clear above says
        // it is for, and it was missing: a wake that landed BETWEEN two spins
        // set the flag, and this expression then took the `else` and drove the
        // transport for the caller's FULL timeout, so the pending work waited
        // out the very budget the wake exists to cut short. Measured with a
        // guard condition triggered from another thread just before a 400 ms
        // spin: 400 ms to dispatch, against 50 ms for the same trigger issued
        // while the spin was already parked in `wait_ms`. Being woken means
        // there IS work, so the right timeout is 0 — poll every session
        // non-blockingly and go dispatch it, which is what the comment at the
        // swap has claimed since Phase 104.C.6.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        let primary_drive_timeout_ms = {
            if was_woken {
                // Issue 1385 — drain the wake PRIMITIVE too.
                //
                // `nros_rmw_runtime_wake_cb` sets both halves of one signal:
                // the flag, and the platform primitive. The swap above
                // consumed the flag and this arm returns without entering the
                // wait, so a primitive left posted makes the NEXT spin's
                // `wait_ms` return instantly on a signal already acted on —
                // that spin does not wait at all, and whatever it should have
                // waited for is dispatched a whole spin late.
                //
                // `wait_ms(0)` is the non-blocking take: every port's wait is a
                // deadline (`sem_timedwait`, `k_sem_take`, `xSemaphoreTake`),
                // so zero means "take it if it is there", never "wait
                // forever".
                //
                // Measured, not reasoned: with the C executor installing a
                // callback (the other half of 1385), an arrival taken by this
                // arm left the spin after it returning in 0 ms where it owed
                // 60 ms of waiting — which is what `node_guard_condition.c`'s
                // mid-spin case caught, and what `executor_backend_wake.c`'s
                // second lower bound now pins. Latent until then only because
                // no C spin had ever entered the wait arm.
                if let Some(wake) = s.node_wake.as_ref() {
                    let _ = wake.wait_ms(0);
                }
                0
            } else if let Some(wake) = s.node_wake.as_ref() {
                // phase-521 W6 (RFC-0113 D2) — the wait is on the wake object
                // whatever the session's form. A session that states no
                // readiness form is refused at open (D5), so the transport's
                // own `recv` is never the wait any more. A `Notify` session
                // whose callback is live posts this object on an arrival; a
                // `Waitable` session was parked on above. What reaches here
                // unwoken by its data (a wake fan-out with no free member, more
                // waitable sessions than one park multiplexes) is the case
                // `entry_spin_budget` keeps on the short budget, so the wait
                // stays bounded by it and the drain below picks the data up.
                // phase-436 — after a park this wait has a zero timeout and
                // the park has already waited on this same object, so it is a
                // second syscall that can only time out. Measured on a native
                // sched task: one extra futex wait per iteration, doubling the idle
                // context switches. A signal that lands between the park's
                // return and here stays posted and ends the next park at once,
                // which costs one spin and loses nothing.
                if !parked {
                    // phase-509 P9b item 3 -- the wait is a window too: the
                    // wake object is the executor's (`Arc`, set at open and
                    // never replaced), reached through a raw pointer.
                    let wake: *const super::node_wake::NodeWake = &**wake;
                    let _window = window_lock.map(super::exec_lock::Window::open);
                    // SAFETY: the object outlives the executor's open window.
                    let _ = unsafe { &*wake }.wait_ms(timeout_ms as u32);
                }
                // SAFETY: the lock is held again.
                s = unsafe { &mut *this };
                // Drain any flag the cb set while we were waiting.
                let _ = s.wake_flag.swap(false, portable_atomic::Ordering::SeqCst);
                0
            } else {
                // No wake object linked (a port that supplies no
                // `nros_platform_wake_*`): the backend's drive is the only
                // wait there is.
                timeout_ms
            }
        };

        // std builds without rmw-cffi (mock-session tests, future alternative
        // backends) keep the original "drive_io is non-blocking" assumption.
        // `std` implies `alloc`, so this is the only std configuration the arm
        // above does not cover.
        #[cfg(all(feature = "alloc", not(feature = "rmw-cffi")))]
        let primary_drive_timeout_ms = 0;

        // no_std without (alloc + rmw-cffi) keeps the legacy
        // full-timeout drive_io call.
        #[cfg(all(
            not(feature = "alloc"),
            not(all(feature = "alloc", feature = "rmw-cffi"))
        ))]
        let primary_drive_timeout_ms = timeout_ms;

        // issue 0324 — the primary session's I/O result is TRACKED, not
        // discarded. See `consecutive_io_failures` for why this is a counter
        // rather than an early return.
        match s.drive_primary(primary_drive_timeout_ms) {
            Ok(()) => s.consecutive_io_failures = 0,
            Err(e) => {
                // Issue 2576 — the one failure that is a verdict, kept apart
                // from the tally so a caller can tell it from a transient.
                if e == TransportError::SessionLost {
                    s.session_lost = true;
                }
                s.consecutive_io_failures = s.consecutive_io_failures.saturating_add(1)
            }
        }
        for extra in s.extra_sessions.iter_mut() {
            // Best-effort BY DESIGN: extra sessions are bridge / multi-domain
            // attachments, and one of them failing must not stall the primary
            // spin. The old code expressed this the same way it expressed the
            // primary's discarded error — identically — so the intent was
            // invisible. It is now the only `let _ =` of the two.
            let _ = extra.drive_io(0);
        }

        // phase-359 W4 — ONE clock read per spin, shared by the delta below and
        // every consumer further down. Replaces the std/no_std delta pair AND
        // two ad-hoc `static EPOCH: OnceLock<Instant>` blocks that each kept
        // their own std-only epoch.
        let now_us_this_spin = s.now_us();
        // phase-474 I11 -- the release instant is the end of the park, so it
        // is judged on this read, before any dispatch of this spin.
        if let Some(now) = now_us_this_spin {
            s.record_grid_release(now);
        }

        // Same rule on both flavours: measure elapsed when a clock exists, else
        // credit the REQUESTED timeout. That fallback was previously reachable
        // only on no_std; on std `Instant` always answered. It stays unreachable
        // on std for the same reason — `now_us()` is infallible there — so this
        // is one expression, not a behaviour change.
        let delta_us = match now_us_this_spin {
            Some(now) => {
                let prev = s
                    .last_spin_end_us
                    .unwrap_or_else(|| spin_start_us.unwrap_or(now));
                s.last_spin_end_us = Some(now);
                now.saturating_sub(prev)
            }
            None => (timeout_ms as u64).saturating_mul(1000),
        };

        // phase-430 W1 — the silence watch is credited the SAME `delta_us` the
        // wall timers below are, which is the whole of its unit argument: the
        // diagnostic arrives after as much time as this image's own wall timers
        // believe has passed, on whatever clock it actually has.
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        s.note_sim_time_silence(delta_us);

        if !s.spin_quantization_checked && timeout_ms > 0 {
            s.spin_quantization_checked = true;
            // The TIER's declared cadence, not the capped park bound. Since
            // phase-436 W1 the two differ whenever a timer is due sooner than
            // the budget, and auditing the cap would compare the timer period
            // against itself — an exact multiple every time, so issue 0515's
            // warning would go silent on precisely the images that have a
            // timer to quantize. `spin_nominal_us` is the declared cadence
            // (`set_spin_nominal_us`, else the caller's timeout), recorded at
            // the top of this spin before any capping.
            s.spin_quantization_us = s.spin_nominal_us;
            s.audit_spin_quantization(s.spin_quantization_us);
        }
        (now_us_this_spin, delta_us)
    }

    /// Drive I/O and dispatch callbacks forever — the body of an RTOS task.
    ///
    /// EXTENSION. Not a rename of upstream's `spin`: the `!` is the
    /// point. A bare-metal entry has no shutdown source to return TO, and
    /// declaring that lets the compiler drop the epilogue and lets the caller
    /// write it as the last expression of a `-> !` task body with no
    /// `unreachable!()`. [`spin`](Self::spin) is the verb that can end, and it
    /// is upstream's.
    ///
    /// Was `spin(Duration) -> !`, which squatted on rclrs's name
    /// with a different contract (a ported `executor.spin(SpinOptions)` line
    /// had to be renamed by hand, the one edit on the tutorial's happy path
    /// that no real difference forced). ~~`spin_default()`~~ went with it: it named
    /// a 50 ms poll interval and had zero call sites, and the interval is now
    /// [`SpinOptions::poll_interval`], defaulting to
    /// [`DEFAULT_SPIN_POLL_INTERVAL`](super::types::DEFAULT_SPIN_POLL_INTERVAL).
    ///
    /// **Envelope.** Only `poll_interval` and `stop_on_first_error` can mean
    /// anything here; `timeout`, `only_next` and `max_callbacks` are ENDING
    /// conditions and this verb does not end. Passing one is a caller error and
    /// says so at `LOG_ERR` on entry rather than being quietly dropped — a
    /// discarded ending condition is precisely the "compiles and differs" case
    /// the ROS 2 adoption rule exists to make loud, and a `-> !` signature has no other
    /// channel. `stop_on_first_error` likewise cannot RETURN the error; it
    /// logs it and keeps spinning, because a task body has nowhere to put it.
    ///
    /// ```ignore
    /// let mut executor = Executor::open(&config)?;
    /// executor.register_subscription::<Int32, _>("/topic", |msg| { /* ... */ })?;
    /// executor.spin_forever(SpinOptions::default()); // never returns
    /// ```
    pub fn spin_forever(&mut self, opts: SpinOptions) -> ! {
        if opts.timeout.is_some() || opts.only_next || opts.max_callbacks.is_some() {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "spin_forever: an ending condition (timeout / only_next / max_callbacks) \
                 was supplied to a verb that never returns and is being IGNORED \
                 -- use `Executor::spin` for a loop that can end"
            );
        }
        let poll = opts.poll_interval;
        let report_errors = opts.stop_on_first_error;
        loop {
            let mut first_error = None;
            self.spin_once_capturing(poll, &mut first_error);
            if report_errors && let Some(e) = first_error {
                nros_log::log_error!(
                    nros_log::get_logger("nros"),
                    "spin_forever: a callback failed ({:?}); `stop_on_first_error` cannot \
                     end a `-> !` loop, so this is a report, not a stop",
                    e
                );
            }
        }
    }

    /// Execute the work that is ready NOW and return — rclcpp's
    /// `Executor::spin_some(max_duration)`.
    ///
    /// ADOPT-BOUNDED. Upstream's drain verb: collect what is ready,
    /// execute it, come back. It never waits for new work — that is
    /// [`spin_once`](Self::spin_once), which takes a budget and blocks on the
    /// transport until it expires.
    ///
    /// **Envelope, two ways it is weaker than rclcpp's:**
    ///
    /// * rclcpp collects the ready set ONCE and executes it. One
    ///   `spin_once(0)` here is already that whole set, so this
    ///   would be a single call — except a callback may enqueue work for
    ///   another entity, which rclcpp's `spin_all` re-collects and its
    ///   `spin_some` leaves for the next call. Ours re-drains until a pass does
    ///   NO work, which is `spin_all`'s answer, because the alternative is
    ///   work sitting in the arena until someone spins again. Bounded by
    ///   `max`, so a callback that feeds itself cannot wedge the caller.
    /// * `max` is checked BETWEEN passes, never inside one, so it is a floor on
    ///   when this returns and not a ceiling: a single long callback overruns
    ///   it. There is no preemption here to make it a ceiling.
    ///
    /// `max` of [`Duration::ZERO`](core::time::Duration::ZERO) means no limit —
    /// rclcpp's own default — and is the spelling a build with no clock must
    /// use. A non-zero `max` on a clockless build is an ERROR rather than an
    /// unbounded drain (the same rule as `spin`'s `timeout`).
    ///
    /// The `Result` is about that PRECONDITION and nothing else. A failed
    /// callback is counted in each pass's `SpinOnceResult` and does not end the
    /// drain, matching `spin`'s default (`SpinOptions::stop_on_first_error` is
    /// `false`); rclcpp's `spin_some` returns `void` and reports callback
    /// failures nowhere at all.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Drain the ready set, then get on with the caller's own work.
    /// executor.spin_some(core::time::Duration::ZERO)?;
    /// ```
    pub fn spin_some(&mut self, max: core::time::Duration) -> Result<(), NodeError> {
        let bounded = !max.is_zero();
        let start_us = self.now_us();
        if bounded && start_us.is_none() {
            // issue 0709
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "spin_some: a max duration was requested but this build has no clock \
                 - install one with `ExecutorConfig::clock_us`, or pass \
                 `Duration::ZERO` for rclcpp's unbounded default"
            );
            return Err(NodeError::NotInitialized);
        }
        let max_us = max.as_micros().min(u64::MAX as u128) as u64;

        // TEMPORARY (phase-554 W3 slice C deletes it) -- as in `spin`.
        self.open_pending_on_configured_name()?;
        // The declared endpoint inventory's first-spin check, returned.
        self.seal_inventory()?;

        // No `enter_spin_loop` here, deliberately: `is_spinning` answers "a
        // blocking loop is running that a peer's `cancel()` has to reach", and
        // this verb returns on its own. Raising the flag for the length of a
        // drain would make a `cancel()` from another task look acted-upon when
        // nothing was waiting for it.
        loop {
            let result = self.spin_once(core::time::Duration::ZERO);
            if !result.any_work() {
                break;
            }
            if bounded
                && let (Some(start), Some(now)) = (start_us, self.now_us())
                && now.saturating_sub(start) >= max_us
            {
                break;
            }
        }
        Ok(())
    }

    // RFC-0108 D9, issue 2675.
    /// [`spin_some`](Self::spin_some) through a raw pointer, for a caller
    /// whose callbacks may call back into this executor: each pass is a
    /// [`spin_once_raw`](Self::spin_once_raw), and the clock is read through
    /// a reference that lives for that read alone.
    ///
    /// # Safety
    /// As [`spin_once_raw`](Self::spin_once_raw).
    pub unsafe fn spin_some_raw(
        this: *mut Self,
        max: core::time::Duration,
    ) -> Result<(), NodeError> {
        let bounded = !max.is_zero();
        // SAFETY: the caller's contract; the reference ends with the read.
        let now_us = || unsafe { (*this).now_us() };
        let start_us = now_us();
        if bounded && start_us.is_none() {
            // issue 0709 -- as `spin_some`.
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "spin_some: a max duration was requested but this build has no clock \
                 - install one with `ExecutorConfig::clock_us`, or pass \
                 `Duration::ZERO` for rclcpp's unbounded default"
            );
            return Err(NodeError::NotInitialized);
        }
        let max_us = max.as_micros().min(u64::MAX as u128) as u64;
        loop {
            // SAFETY: the caller's contract.
            let result = unsafe { Self::spin_once_raw(this, core::time::Duration::ZERO) };
            if !result.any_work() {
                break;
            }
            if bounded
                && let (Some(start), Some(now)) = (start_us, now_us())
                && now.saturating_sub(start) >= max_us
            {
                break;
            }
        }
        Ok(())
    }

    // ========================================================================
    // spin_one_period (no_std)
    // ========================================================================

    /// Process one iteration and return remaining sleep time.
    ///
    /// This is `no_std` compatible — the caller is responsible for the actual
    /// delay using platform-specific sleep.
    ///
    /// # Arguments
    /// * `period_ms` - Target period in milliseconds
    /// * `elapsed_ms` - Time elapsed since last call (used for timer ticking)
    ///
    /// # Example
    ///
    /// ```ignore
    /// loop {
    ///     let r = executor.spin_one_period(10, elapsed_ms);
    ///     platform_sleep_ms(r.remaining_ms);
    /// }
    /// ```
    pub fn spin_one_period(&mut self, period_ms: u64, elapsed_ms: u64) -> SpinPeriodPollingResult {
        let result = self.spin_once(core::time::Duration::from_millis(elapsed_ms));
        SpinPeriodPollingResult {
            work: result,
            remaining_ms: period_ms.saturating_sub(elapsed_ms),
        }
    }
}

// ============================================================================
// `/rosout` (cfg rosout) -- phase-556 W13
// ============================================================================

#[cfg(feature = "rosout")]
impl<'s> Executor<'s> {
    /// Is there a node whose `/rosout` writer has not been created yet?
    #[inline]
    pub(crate) fn rosout_pending(&self) -> bool {
        self.nodes
            .iter()
            .any(|r| matches!(r.rosout, super::node_record::RosoutWriter::Pending))
    }

    /// Create the `/rosout` writer of every node that does not have one yet.
    ///
    /// A reconcile at the head of the spin, as the parameter services are,
    /// for their reason: a node may be built before the transport can serve
    /// it, and an entry builds its nodes before it spins. A failure is
    /// reported once per node and not retried: the usual cause is a pool the
    /// image did not size, which a later spin cannot change.
    #[inline(never)]
    pub(crate) fn reconcile_rosout(&mut self) {
        use super::node_record::RosoutWriter;
        for index in 0..self.nodes.len() {
            if !matches!(self.nodes[index].rosout, RosoutWriter::Pending) {
                continue;
            }
            let node = super::node_record::NodeId::from_raw(index as u8);
            let created = create_rosout_pub(self, node);
            let state = match created {
                Ok(handle) => RosoutWriter::Up(handle),
                Err(e) => {
                    let mut fqn = heapless::String::<256>::new();
                    let r = &self.nodes[index];
                    if let Ok(f) = crate::names::fully_qualified_name(&r.name, &r.namespace) {
                        let _ = fqn.push_str(f.as_str());
                    }
                    report_rosout_refused(fqn.as_str(), e);
                    RosoutWriter::Refused
                }
            };
            self.nodes[index].rosout = state;
        }
        // The node builder already asked; asking again is free once installed,
        // and a refusal here is the one that is reported.
        if !crate::rosout::enable() {
            Self::report_rosout_queue_refused();
        }
    }

    /// Say, once, that the `/rosout` queue could not be installed.
    #[cold]
    #[inline(never)]
    fn report_rosout_queue_refused() {
        static REPORTED: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);
        if REPORTED.swap(true, portable_atomic::Ordering::Relaxed) {
            return;
        }
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "the /rosout log queue could not be installed because the log sink table is \
             full ({} sinks); no record reaches /rosout.",
            nros_log::MAX_ADDED_SINKS
        );
    }

    /// Publish every queued log record on the `/rosout` writer of the node
    /// whose logger raised it.
    ///
    /// Routing: a record from a node's logger, or from a logger below it
    /// (`<node>.<child>`, Iron and Jazzy), goes to that node's writer; any
    /// other record (the pump's own loss report, a scope that admits free
    /// loggers) goes to the first node's. No allocation.
    #[inline(never)]
    pub(crate) fn pump_rosout(&mut self) {
        if !self.nodes.iter().any(|r| r.rosout.publisher().is_some()) {
            // Nowhere to publish. Leave the queue alone: a node outside the
            // table (a legacy C `rclc_node_init_default` node) may be pumping
            // it through the explicit spelling.
            return;
        }
        let nodes = &self.nodes;
        let primary = &*self.session;
        let extras = &self.extra_sessions;
        let domain_id = self.domain_id;
        let result = crate::rosout::pump_routed(|logger, bytes| {
            let Some((p, idx)) = rosout_route_on(nodes, logger) else {
                return Err(());
            };
            // Issue 2956 -- the writer is on-demand: published through its
            // node's session, with the topic rebuilt for the call.
            let session = if idx == 0 {
                Some(primary)
            } else {
                extras.get((idx - 1) as usize)
            };
            match session {
                Some(s) => session::publish_on_demand::<nros_rcl_interfaces::msg::Log>(
                    s, p, domain_id, bytes,
                )
                .map_err(|_| ()),
                None => Err(()),
            }
        });
        if let Err((_, e)) = result {
            Self::report_rosout_publish_failed(e);
        }
    }

    /// Say, once, that a `/rosout` publish was refused. Once, because the
    /// line itself is a log record bound for `/rosout`.
    #[cold]
    #[inline(never)]
    fn report_rosout_publish_failed(e: NodeError) {
        static REPORTED: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);
        if REPORTED.swap(true, portable_atomic::Ordering::Relaxed) {
            return;
        }
        nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "a /rosout publish was refused ({:?}); records are lost until the transport \
             accepts them again. Reported once.",
            e
        );
    }

    /// `node` publishes no `/rosout` (rclcpp's `NodeOptions::enable_rosout(false)`).
    /// Drops its writer if it has one, and keeps the next spin from creating
    /// it. Its logger's records then go to the first node that still has a
    /// writer.
    pub fn disable_rosout_on(&mut self, node: super::node_record::NodeId) {
        if let Some(r) = self.nodes.get_mut(node.index()) {
            r.rosout = super::node_record::RosoutWriter::Off;
        }
    }

    /// Whether `node`'s runtime-owned `/rosout` writer is up.
    #[must_use]
    pub fn rosout_writer_is_up(&self, node: super::node_record::NodeId) -> bool {
        self.nodes
            .get(node.index())
            .is_some_and(|r| r.rosout.publisher().is_some())
    }

    /// Drop every node's `/rosout` writer (close and drop). Every node is
    /// left `Off`, so a later spin does not recreate one.
    pub(crate) fn release_rosout(&mut self) {
        for r in self.nodes.iter_mut() {
            r.rosout = super::node_record::RosoutWriter::Off;
        }
    }
}

// ============================================================================
// Parameter services (cfg param-services)
// ============================================================================

#[cfg(feature = "param-services")]
impl<'s> Executor<'s> {
    /// Register the 6 ROS 2 parameter services for this node.
    ///
    /// Creates service servers for `get_parameters`, `set_parameters`,
    /// `set_parameters_atomically`, `list_parameters`, `describe_parameters`,
    /// and `get_parameter_types`.
    ///
    /// The service names follow the ROS 2 convention: `/{namespace}/{node_name}/{suffix}`.
    /// For the default namespace `/`, this becomes `/{node_name}/{suffix}` (e.g.
    /// `/sentinel/list_parameters`).
    ///
    /// Parameter services are stored outside the arena and don't consume
    /// callback slots.
    ///
    /// Every node served this way also PUBLISHES
    /// `/parameter_events` (`rcl_interfaces/msg/ParameterEvent`), rclcpp's and
    /// rclrs's default: a start-up event, then one event per declare, set and
    /// undeclare. One VOLATILE publisher per node, as stock
    /// ([`PARAM_EVENT_PUBLISHERS`](crate::parameter_services::PARAM_EVENT_PUBLISHERS)).
    /// A node opts out with
    /// [`disable_parameter_events_on`](Self::disable_parameter_events_on)
    /// (rclc's `notify_changed_over_dds = false`).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let config = ExecutorConfig::from_env().node_name("talker");
    /// let mut executor = Executor::open(&config)?;
    /// executor.register_parameter_services()?;
    /// executor.declare_parameter("start_value", ParameterValue::Integer(0));
    /// ```
    pub fn register_parameter_services(&mut self) -> Result<(), NodeError> {
        // Issue 1706 -- six services over a store that does not exist would
        // answer every request with "not declared"; say what went wrong
        // instead (`report_parameter_store_refused` has named the size).
        if !self.ensure_parameter_store() {
            return Err(NodeError::Transport(TransportError::BadAlloc));
        }
        if let Some(params) = &mut self.params {
            params.requested = true;
        }
        // phase-426 W3 — with no node yet, RECORD the request and stop. The
        // reconcile's no-node fallback publishes under the executor's own
        // identity, and taking it here would pin node 0 to that name before the
        // node that IS node 0 has been built — which is the pre-W3 behaviour
        // this work item exists to remove. Every generated entry arrives in
        // exactly this state (`apply_param_services` runs ahead of the per-node
        // `register` calls, by design), so the fallback belongs on the spin
        // path, where "no node" has stopped being merely "not yet".
        if self.nodes.is_empty() {
            return Ok(());
        }
        // Issue 2304 -- an explicit caller (the C and C++ APIs) gets the error
        // AND the line naming the node and the service, through the reporter
        // the spin uses (once; issue 1271). The C API used to turn this into a
        // bare RCL_RET_ERROR with nothing on the console.
        let result = self.reconcile_parameter_services();
        if let Err(e) = &result {
            self.report_parameter_service_reconcile_failure(e.clone());
        }
        result
    }

    /// phase-426 W3 — is there a node whose six services are not up yet?
    ///
    /// The cheap half of the reconcile, kept separate so `spin_once` can test
    /// it without carrying the reconcile's frame (see below).
    #[inline]
    pub(crate) fn parameter_services_pending(&self) -> bool {
        self.params.as_deref().is_some_and(|p| {
            p.requested
                && p.services.len() < self.nodes.len().max(1)
                // Issue 1268 — a failure that cannot change is not pending
                // work. This used to retry six `create_service` calls on EVERY
                // spin, for the life of an image that would never serve them,
                // and the result was discarded; 1271 made it say so once, which
                // left the retrying. An explicit
                // `register_parameter_services()` still tries, because that is
                // a caller asking rather than the spin guessing.
                && p.reconcile_failure.as_ref().is_none_or(|f| !f.permanent)
        })
    }

    /// Issue 1271 -- say, once, that the parameter services could not be
    /// created, instead of discarding the result on every spin.
    ///
    /// The spin keeps retrying (a node registered later, or a transport that
    /// comes up late, may still succeed); this only decides whether anyone is
    /// told. Cold and out of line: it formats, and `spin_once`'s frame must
    /// not carry that.
    #[cold]
    #[inline(never)]
    fn report_parameter_service_reconcile_failure(&mut self, e: NodeError) {
        let Some(params) = self.params.as_deref_mut() else {
            return;
        };
        if params.reconcile_failure_reported {
            return;
        }
        params.reconcile_failure_reported = true;
        // Issue 1268 — name the node and the service. "could not be created
        // ({:?})" named neither, so a reader could not tell a name too long for
        // one node from a backend that will serve none of the six.
        let (node_fqn, service, permanent) = match params.reconcile_failure.as_ref() {
            Some(f) => (f.node_fqn.as_str(), f.service, f.permanent),
            None => ("<unknown node>", "<unknown service>", false),
        };
        // issues 1271, 1268
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "parameter services could not be created for node {} at service {}: {:?}. \
             `ros2 param` cannot reach {} of this image's {} node(s). {}",
            node_fqn,
            service,
            e,
            self.nodes.len().max(1) - params.services.len(),
            self.nodes.len().max(1),
            if permanent {
                "Not retrying: this failure cannot change without a rebuild."
            } else {
                "Retrying on every spin; logged once."
            }
        );
    }

    /// phase-426 W3 — publish one set of six under every node that does not
    /// have one yet.
    ///
    /// **Why a reconcile and not a registration.** `nros::main!` emits
    /// `apply_param_services` BEFORE its per-node `register` calls, by design:
    /// the store has to exist when each component cell captures it. So at the
    /// moment the request is made the node table is EMPTY and there is no FQN
    /// to publish under — registering there is how the six ended up pinned to
    /// the executor's own identity in the first place. The request is recorded
    /// and satisfied here, at the head of every spin, exactly as
    /// `reconcile_ros_time_source` does for `use_sim_time` and for the same
    /// reason.
    ///
    /// **An executor with no registered node still gets one set**, under its
    /// own `node_name`/`namespace` and keyed `NodeId::PRIMARY` — the identity
    /// [`declare_parameter`](Self::declare_parameter) writes to. That is the
    /// pre-W3 behaviour, preserved for the direct-API images that never call
    /// `node_builder` (`param-chatter-talker` is one), and it is keyed the same
    /// as the first node record, so a node registered later inherits the set
    /// rather than getting a second one under a different name.
    ///
    /// Cheap in the settled case: one length comparison — but the FRAME is not
    /// cheap, so it is `inline(never)` and the spin site tests
    /// [`parameter_services_pending`](Self::parameter_services_pending) first.
    /// Building one set used to materialise six `EmbeddedServiceServer`s by
    /// value (2 x `PARAM_SERVICE_BUFFER_SIZE` each, ~48 KiB at the 4096
    /// default) before they were boxed; inlined into `spin_once` that landed
    /// on every spin frame whether or not the branch was taken. Issue 1270
    /// took the buffers out of the set -- one pair per executor, allocated on
    /// the heap directly -- but the set still carries six backend handles and
    /// a name, so the frame stays out of `spin_once`. Issue 0756's rule one
    /// call up — a parameter-service frame does not fit an embedded thread
    /// stack, and `test_open_threaded_spawn_and_halt` died with a bare SIGSEGV
    /// the first time this was reachable from the spin path.
    #[inline(never)]
    pub(crate) fn reconcile_parameter_services(&mut self) -> Result<(), NodeError> {
        let Some(params) = self.params.as_deref() else {
            return Ok(());
        };
        if !params.requested {
            return Ok(());
        }
        // The nodes wanted, minus the ones already served. Collected first
        // because building a set borrows `self.session` mutably while
        // `self.nodes` / `self.params` are still borrowed by the scan.
        let want = self.nodes.len().max(1);
        if params.services.len() >= want {
            return Ok(());
        }
        //
        // Issue 2815 -- INDICES only. This list used to carry each node's name
        // and namespace (two `String<64>`s, ~130 bytes) for every slot the
        // node table can hold, which made this frame 9,344 bytes on a
        // Cortex-M. Called from `pass` (9,472 more), it overflowed a 16 KiB
        // main stack in ONE `sub sp`, past the MPU guard and into `.data`, so
        // the image faulted somewhere unrelated with no guard fault. The
        // names are read per node in the loop below, one pair at a time.
        let mut todo: heapless::Vec<u8, { crate::param_sizing::MAX_SERVICE_SETS }> =
            heapless::Vec::new();
        for index in 0..want {
            let key = nros_params::NodeKey::new(index as u8);
            if params.services.iter().any(|set| set.param_node() == key) {
                continue;
            }
            if todo.push(index as u8).is_err() {
                return Err(NodeError::NodeTableFull);
            }
        }
        // Issue 1270 -- the ONE buffer pair every set is answered through,
        // allocated with the first set so an image that declares parameters
        // and serves none pays nothing for it. `params` is `Some` here: the
        // scan above returned early otherwise.
        // Issue 1812 -- a carved home hands its pair over with the state, so
        // this is reached only on the heap fallback.
        if let Some(params) = self.params.as_deref_mut()
            && params.buffers.is_none()
        {
            // Issue 1551 — an exhausted heap is an error this fn returns, not
            // an abort through libstd's OOM hook.
            #[cfg(feature = "alloc")]
            {
                params.buffers = Some(
                    crate::parameter_services::ParamServiceBuffers::try_with_capacity(
                        crate::parameter_services::param_service_buffer_bytes(),
                    )
                    .ok_or(NodeError::Transport(TransportError::BadAlloc))?,
                );
            }
            #[cfg(not(feature = "alloc"))]
            return Err(NodeError::Transport(TransportError::BadAlloc));
        }
        for index in todo {
            let (name, namespace) = match self.nodes.get(usize::from(index)) {
                Some(record) => (record.name.clone(), record.namespace.clone()),
                // No node table entry: the executor's own implicit primary
                // identity, which is what `NodeId::PRIMARY` means.
                None => (self.node_name.clone(), self.namespace.clone()),
            };
            // Issue 2387 -- the set is built IN PLACE, in the state's next
            // inline slot. It used to come back from the builder by value and
            // be pushed, which moved six backend handles and a name through
            // this frame and the builder's; on the S32K344 island that
            // overflowed main's 16 KiB while the entities registered. `params`
            // is `Some`: the scan above returned early otherwise (issue 0756:
            // a `ParamState` is never built by value either).
            let Some(params) = self.params.as_deref_mut() else {
                return Err(NodeError::Transport(TransportError::BadAlloc));
            };
            let services = &mut params.services;
            if services.is_full() {
                return Err(NodeError::NodeTableFull);
            }
            let len = services.len();
            // SAFETY: `len < capacity`, so the slot is inside the vector's
            // storage and past its initialised prefix; `set_len` below runs
            // only once the builder has initialised it.
            let slot = unsafe { services.as_mut_ptr().add(len) };
            let built = unsafe {
                Self::build_parameter_service_set_at(
                    &mut self.session,
                    self.domain_id,
                    slot,
                    nros_params::NodeKey::new(index),
                    &name,
                    &namespace,
                )
            };
            match built {
                // SAFETY: the builder initialised the slot at `len`.
                Ok(()) => unsafe { services.set_len(len + 1) },
                Err((e, service)) => {
                    // Issue 1268 — keep WHAT failed and WHERE, for the one log
                    // line, and decide once whether retrying could ever help.
                    // `Unsupported` from the transport is a property of the
                    // build (the backend has no descriptor for the
                    // `rcl_interfaces` types), so a later spin asks the same
                    // question and gets the same answer.
                    let permanent = matches!(e, NodeError::Transport(TransportError::Unsupported));
                    let mut node_fqn = heapless::String::<256>::new();
                    if let Ok(fqn) = crate::names::fully_qualified_name(&name, &namespace) {
                        let _ = node_fqn.push_str(fqn.as_str());
                    }
                    params.reconcile_failure =
                        Some(crate::parameter_services::ParamServiceReconcileFailure {
                            node_fqn,
                            service,
                            permanent,
                        });
                    return Err(e);
                }
            }
            // phase-430 W2 — "declare `use_sim_time` on EVERY node, as rclcpp
            // does", said where the nodes finally exist. This is the only place
            // that knows the full set: `ensure_parameter_store` runs before any
            // node record does, so it can only seed the implicit PRIMARY, and
            // the further nodes an image composes onto one executor arrive
            // later. Seeding as each set of six goes up keeps the two in step —
            // the parameter is declared on exactly the nodes a
            // `ros2 param set <node> use_sim_time true` can reach.
            //
            // Idempotent by construction: `declare` refuses a name the node
            // already holds and the placeholder flag is only raised on
            // acceptance, so re-seeding PRIMARY here neither duplicates the
            // entry nor re-marks an application's own declaration as ours.
            self.seed_use_sim_time_default(super::node_record::NodeId::from_raw(index));
            // Issue 2023 — and `/parameter_events`, as rclcpp's and rclrs's
            // node does from its constructor. Seeded AFTER `use_sim_time`, so
            // the node's start-up event names it, as upstream's does.
            self.start_parameter_events_for_served_node(super::node_record::NodeId::from_raw(
                index,
            ));
        }
        // Issue 1271 -- every node is served now, so a later failure (a node
        // registered after this one) is news again and earns its own line.
        if let Some(params) = self.params.as_deref_mut() {
            params.reconcile_failure_reported = false;
            // Issue 1268 -- and drop the record with it, so a later failure is
            // reported against the node it actually happened on.
            params.reconcile_failure = None;
        }
        Ok(())
    }

    /// phase-426 W3 — create the six service servers for ONE node.
    ///
    /// Split out of [`register_parameter_services`](Self::register_parameter_services)
    /// because there are now N of these per image rather than one, and because
    /// the six `create_param_srv` call sites are what
    /// `check-infra-queryable-counts` reads to hold `PARAM_SERVICE_QUERYABLES`
    /// to the number of queryables a set actually claims.
    ///
    /// Issue 2387 -- the set is written at `slot`
    /// ([`ParameterServiceServers::init_at`]), never returned by value. An
    /// associated fn over the session alone, so the caller can hold the slot
    /// (inside `self.params`) while the session creates the handles.
    ///
    /// # Safety
    ///
    /// As [`ParameterServiceServers::init_at`]: `slot` is valid for writes and
    /// holds no live value; on `Ok` it holds an initialised set.
    #[inline(never)]
    unsafe fn build_parameter_service_set_at(
        session: &mut session::ConcreteSession,
        domain_id: u32,
        slot: *mut crate::parameter_services::ParameterServiceServers,
        node: nros_params::NodeKey,
        node_name: &str,
        namespace: &str,
    ) -> Result<(), (NodeError, &'static str)> {
        use crate::parameter_services::{
            DescribeParameters, GetParameterTypes, GetParameters, ListParameters,
            ParamService as Svc6, ParameterServiceServers, SetParameters, SetParametersAtomically,
        };
        use nros_core::RosService;

        // The node FQN, from the one implementation. This was the third
        // hand-rolled copy of the same join (`crate::names::fully_qualified_name`
        // is the first, `Node::fully_qualified_name` was the second) — and the
        // three did not agree: this one absolutised a bare namespace, that one
        // did not. A join with three spellings has no answer to "what does the
        // tree do with `my_ns`".
        let node_fqn = crate::names::fully_qualified_name(node_name, namespace)
            .map_err(|()| (NodeError::NameTooLong, "get_parameters"))?;
        // The service names below still take the two halves separately.
        let ns: &str = namespace;
        let nn: &str = node_name;

        /// Build a service name like `{node_fqn}/{suffix}` and create the server handle.
        ///
        /// Issue 1268 — the error carries the SUFFIX, so a failure can name the
        /// service a tool would have called instead of "one of six".
        ///
        /// Issue 2387 -- never inlined: its name buffer and `ServiceInfo`
        /// are one frame at a time, not six side by side in the builder's.
        #[inline(never)]
        fn create_param_srv<Svc>(
            session: &mut session::ConcreteSession,
            domain_id: u32,
            node_fqn: &str,
            namespace: &str,
            node_name: &str,
            suffix: &'static str,
        ) -> Result<session::RmwServiceServer, (NodeError, &'static str)>
        where
            Svc: RosService,
            Svc::Request: crate::rmw_type_registry::MessageForRmw,
            Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        {
            // Issue 1268 — REGISTER THE TYPES FIRST, exactly as a typed user
            // service does (`register_service_sized`). A backend that keys
            // topics on a registered type descriptor — Cyclone does — fails
            // `create_service` with `Unsupported` for a type it has never been
            // told about, and nothing else in the image registers the
            // `rcl_interfaces` service types: the generated typesupport of a
            // downstream covers ITS OWN message packages, and the backend bakes
            // in only `ParticipantEntitiesInfo` for the graph. So the six
            // parameter services failed on every spin while the image's own
            // services worked, which is what made the cause look like "no
            // service support" for two phases (the issue-0745 comment).
            //
            // A no-op on backends that need no descriptors (zenoh, xrce), which
            // is why zenoh served this same image all along.
            let register = |e: NodeError| (e, suffix);
            crate::rmw_type_registry::register_type::<Svc::Request>().map_err(register)?;
            crate::rmw_type_registry::register_type::<Svc::Reply>().map_err(register)?;
            let mut name = heapless::String::<256>::new();
            name.push_str(node_fqn)
                .map_err(|_| (NodeError::NameTooLong, suffix))?;
            name.push_str("/")
                .map_err(|_| (NodeError::NameTooLong, suffix))?;
            name.push_str(suffix)
                .map_err(|_| (NodeError::NameTooLong, suffix))?;
            let mut info = ServiceInfo::new(&name, Svc::SERVICE_NAME, Svc::SERVICE_HASH)
                // issue 0824 follow-up — `domain_id` is a PARAMETER, not `self.domain_id`:
                // this is a nested `fn`, not a method, so `self` is not in scope and
                // the original spelling was E0434. It only fails under feature sets
                // that compile this arm, which is why `--all-features` caught it and
                // the narrower lanes did not.
                .with_domain(domain_id)
                .with_namespace(namespace)
                .with_runtime_created(true);
            if !node_name.is_empty() {
                info = info.with_node_name(node_name);
            }
            // issue 0793 — the parameter services get the PARAMETER profile
            // (`rmw_qos_profile_parameters`: KEEP_LAST(1000), reliable,
            // volatile), not the generic services one. `QOS_PROFILE_PARAMETERS`
            // existed with the right depth and had no caller, so every parameter
            // server ran on a depth-10 queue while ROS 2 gives them 1000 — which
            // matters exactly when a tool sets many parameters at once, the case
            // the deep queue is for.
            // Issue 2920 -- the runtime's own profile: fitted, never refused.
            let supported = Session::supported_qos_policies(&*session);
            let qos = super::node::fit_runtime_qos(
                QoSProfile::parameter_services_default(),
                supported,
                "service",
                &name,
            );
            session
                .create_service(&info, qos)
                .map_err(|e| (NodeError::Transport(e), suffix))
        }

        // SAFETY: the caller's contract is `init_at`'s, passed through.
        unsafe {
            ParameterServiceServers::init_at(
                slot,
                // phase-426 W3 — the set carries the node whose parameters it
                // serves, so a handler can never read the store without saying
                // whose parameters it means.
                node,
                // Issue 1271 -- carried so a dropped request is reported
                // against the service a tool actually called.
                node_fqn.as_str(),
                // Issue 1270 -- handles only. The buffers are the executor's
                // one shared pair (`ParamState::buffers`), not six per node.
                |svc| match svc {
                    Svc6::Get => {
                        let h = create_param_srv::<GetParameters>(
                            session,
                            domain_id,
                            &node_fqn,
                            ns,
                            nn,
                            "get_parameters",
                        )?;
                        Ok(h)
                    }
                    Svc6::Set => {
                        let h = create_param_srv::<SetParameters>(
                            session,
                            domain_id,
                            &node_fqn,
                            ns,
                            nn,
                            "set_parameters",
                        )?;
                        Ok(h)
                    }
                    Svc6::SetAtomically => {
                        let h = create_param_srv::<SetParametersAtomically>(
                            session,
                            domain_id,
                            &node_fqn,
                            ns,
                            nn,
                            "set_parameters_atomically",
                        )?;
                        Ok(h)
                    }
                    Svc6::List => {
                        let h = create_param_srv::<ListParameters>(
                            session,
                            domain_id,
                            &node_fqn,
                            ns,
                            nn,
                            "list_parameters",
                        )?;
                        Ok(h)
                    }
                    Svc6::Describe => {
                        let h = create_param_srv::<DescribeParameters>(
                            session,
                            domain_id,
                            &node_fqn,
                            ns,
                            nn,
                            "describe_parameters",
                        )?;
                        Ok(h)
                    }
                    Svc6::GetTypes => {
                        let h = create_param_srv::<GetParameterTypes>(
                            session,
                            domain_id,
                            &node_fqn,
                            ns,
                            nn,
                            "get_parameter_types",
                        )?;
                        Ok(h)
                    }
                },
            )
        }
    }

    /// The node FQNs this executor publishes parameter services
    /// under, in registration order.
    ///
    /// The acceptance question for W3 ("does a two-node image expose both
    /// FQNs?") answered without a wire: the six services are created from
    /// exactly this list, so asserting it asserts what `ros2 param list` will
    /// enumerate. The wire assertion is W6.
    pub fn parameter_service_node_names(
        &self,
    ) -> heapless::Vec<crate::names::ResolvedName, { crate::param_sizing::MAX_SERVICE_SETS }> {
        let mut out = heapless::Vec::new();
        let Some(params) = self.params.as_deref() else {
            return out;
        };
        for set in params.services.iter() {
            let index = set.param_node().raw() as usize;
            let (name, namespace) = match self.nodes.get(index) {
                Some(record) => (record.name.as_str(), record.namespace.as_str()),
                None => (self.node_name.as_str(), self.namespace.as_str()),
            };
            if let Ok(fqn) = crate::names::fully_qualified_name(name, namespace) {
                let _ = out.push(fqn);
            }
        }
        out
    }

    // phase-359 W10 / issue 0080 — ~~`enable_parameter_persistence{,_with}`~~ are
    // GONE with the seam they attached. Issue 0080 ruled on-device parameter
    // persistence a non-goal in July and listed both by name; nothing in the
    // tree ever called them, and the only backend that could be passed
    // (~~`FileParamStore`~~) is deleted. Runtime get/set/describe stay — it is the
    // PERSISTENCE half that was dropped.
}

// ============================================================================
// Lifecycle services (cfg lifecycle-services)
// ============================================================================

/// RFC-0128 D2 (phase-554 W2.b) -- tell a metadata probe that a node's own
/// code made it a lifecycle node. Called by the CODE-facing registrations
/// only, after their machine exists, so a refused registration reports
/// nothing and a launch file's machine (`register_managed_node_on`) is not
/// mistaken for the code's.
#[cfg(feature = "lifecycle-services")]
#[cfg_attr(not(feature = "registration-observer"), allow(unused_variables))]
fn observe_code_managed(namespace: &str, name: &str) {
    #[cfg(feature = "registration-observer")]
    super::registration_observer::observe_lifecycle(
        super::registration_observer::ObservedLifecycle { name, namespace },
    );
}

#[cfg(feature = "lifecycle-services")]
impl<'s> Executor<'s> {
    /// Register the five REP-2002 lifecycle services on this executor.
    ///
    /// After this call, `ros2 lifecycle set|get|list|nodes` can drive the
    /// stored [`LifecyclePollingNodeCtx`](crate::lifecycle::LifecyclePollingNodeCtx)
    /// through the node's lifecycle. The state machine is created fresh
    /// (starting in `Unconfigured`); callers register their transition
    /// callbacks via [`Executor::lifecycle_state_machine_mut`].
    ///
    /// # Safety
    /// Registered callbacks on the state machine are C FFI function pointers.
    /// The caller must keep the callback code and any context it captures
    /// valid for as long as the executor processes services.
    ///
    /// The machine is served under the image's PRIMARY node, the one
    /// [`entity_identity`](Self::entity_identity) gives every executor-level
    /// entity, so `ros2 lifecycle get /<node>` finds it. Only an image that declares no node keeps the executor's
    /// configured name; with none, it is refused
    /// ([`NodeError::LifecycleNodeUnnamed`]) rather than served as
    /// `//get_state`. The machine keeps the executor-scoped key, so the
    /// executor-scoped accessors behave as before, and the primary node
    /// cannot get a second one through
    /// [`register_lifecycle_services_on`](Self::register_lifecycle_services_on).
    // RFC-0128 D8; issues 2626 and 2429.
    pub fn register_lifecycle_services(&mut self) -> Result<(), NodeError> {
        let (nn, ns, _) = self.entity_identity(None)?;
        self.register_lifecycle_services_named(None, &ns, &nn)?;
        observe_code_managed(&ns, &nn);
        Ok(())
    }

    /// The node a lifecycle machine key is served under: its own node, or for
    /// the executor-scoped key the primary node when the image has one
    /// (RFC-0128 D8). `None` only for a zero-node image's machine.
    fn lifecycle_served_on(
        &self,
        key: Option<super::node_record::NodeId>,
    ) -> Option<super::node_record::NodeId> {
        key.or_else(|| (!self.nodes.is_empty()).then_some(super::node_record::NodeId::PRIMARY))
    }

    /// [`register_lifecycle_services`](Self::register_lifecycle_services),
    /// named after `node` rather than the executor's own identity.
    ///
    /// A hosted C++ `rclcpp_lifecycle::LifecycleNode` (as Nav2 uses)
    /// is a node CREATED on the process executor, whose own identity is the
    /// default `node`. Registering through the executor served
    /// `/node/change_state` beside a phantom `/node`, and `ros2 lifecycle get
    /// /velocity_smoother` answered "Node not found". Parameter services were
    /// already per node (the reconcile); this is the same for lifecycle.
    pub fn register_lifecycle_services_on(
        &mut self,
        node: super::node_record::NodeId,
    ) -> Result<(), NodeError> {
        let (ns, nn) = self.node_identity(node)?;
        self.register_lifecycle_services_named(Some(node), &ns, &nn)?;
        observe_code_managed(&ns, &nn);
        Ok(())
    }

    /// `node`'s namespace and final name, as the node table holds them.
    fn node_identity(
        &self,
        node: super::node_record::NodeId,
    ) -> Result<(heapless::String<64>, heapless::String<64>), NodeError> {
        let r = self.node(node).ok_or(NodeError::NotInitialized)?;
        Ok((r.namespace.clone(), r.name.clone()))
    }

    /// RFC-0128 D1: adds `key`'s machine to the table. A node that already
    /// has one is refused rather than replaced (a replacement dropped the
    /// first machine's servers silently, and two C++ `LifecycleNode`s on one
    /// executor overwrote each other that way); a full table is refused with
    /// the error that names the node-table knob.
    fn register_lifecycle_services_named(
        &mut self,
        key: Option<super::node_record::NodeId>,
        ns: &str,
        nn: &str,
    ) -> Result<(), NodeError> {
        // RFC-0128 D8 (issue 2429): a machine is named after a declared
        // node. An empty name would serve `//get_state`, which no
        // `ros2 lifecycle` command can reach.
        if nn.is_empty() {
            return Err(NodeError::LifecycleNodeUnnamed);
        }
        // One machine per node it is SERVED on (issue 2626): the
        // executor-scoped machine is served on the primary node, so a second
        // registration on that node, by either spelling, is refused.
        let served = self.lifecycle_served_on(key);
        if self
            .lifecycle
            .iter()
            .any(|e| e.node == key || (served.is_some() && e.served_on == served))
        {
            return Err(NodeError::LifecycleAlreadyRegistered);
        }
        if self.lifecycle.len() >= crate::lifecycle_services::MAX_LIFECYCLE_MACHINES {
            return Err(NodeError::NodeTableFull);
        }
        use crate::lifecycle_services::{
            ChangeState, GetAvailableStates, GetAvailableTransitions, GetState,
            LifecycleRuntimeState, LifecycleService, LifecycleServiceServers,
        };
        use nros_core::RosService;

        // Build the node FQN from namespace + node_name (same convention as
        // register_parameter_services).
        let mut node_fqn = heapless::String::<256>::new();
        if nros_rmw::canonical_namespace(ns) == nros_rmw::ROOT_NAMESPACE {
            node_fqn.push_str("/").map_err(|_| NodeError::NameTooLong)?;
            node_fqn.push_str(nn).map_err(|_| NodeError::NameTooLong)?;
        } else {
            node_fqn.push_str("/").map_err(|_| NodeError::NameTooLong)?;
            node_fqn
                .push_str(ns.trim_matches('/'))
                .map_err(|_| NodeError::NameTooLong)?;
            node_fqn.push_str("/").map_err(|_| NodeError::NameTooLong)?;
            node_fqn.push_str(nn).map_err(|_| NodeError::NameTooLong)?;
        }

        fn create_lc_srv<Svc>(
            session: &mut session::ConcreteSession,
            domain_id: u32,
            node_fqn: &str,
            namespace: &str,
            node_name: &str,
            suffix: &str,
        ) -> Result<session::RmwServiceServer, NodeError>
        where
            Svc: RosService,
            Svc::Request: crate::rmw_type_registry::MessageForRmw,
            Svc::Reply: crate::rmw_type_registry::MessageForRmw,
        {
            // Issue 1293 — register both halves first, as `create_param_srv`
            // does since issue 1268: Cyclone creates a topic only for a type it
            // holds a descriptor for. Three of the five request types are
            // EMPTY, and an empty schema had no descriptor until codegen gave
            // it rosidl's `structure_needs_at_least_one_member` byte. A no-op
            // on backends that need no descriptors (zenoh, xrce).
            crate::rmw_type_registry::register_type::<Svc::Request>()?;
            crate::rmw_type_registry::register_type::<Svc::Reply>()?;
            let mut name = heapless::String::<256>::new();
            name.push_str(node_fqn)
                .map_err(|_| NodeError::NameTooLong)?;
            name.push_str("/").map_err(|_| NodeError::NameTooLong)?;
            name.push_str(suffix).map_err(|_| NodeError::NameTooLong)?;
            let mut info = ServiceInfo::new(&name, Svc::SERVICE_NAME, Svc::SERVICE_HASH)
                .with_domain(domain_id)
                .with_namespace(namespace)
                .with_runtime_created(true);
            if !node_name.is_empty() {
                info = info.with_node_name(node_name);
            }
            // Issue 2920 -- the runtime's own profile: fitted, never refused.
            let supported = Session::supported_qos_policies(&*session);
            let qos = super::node::fit_runtime_qos(
                QoSProfile::services_default(),
                supported,
                "service",
                &name,
            );
            session
                .create_service(&info, qos)
                .map_err(NodeError::Transport)
        }

        /// Issue 2968 -- create one server's handle and write it into
        /// `servers`, out of line: the handle (648 B on the C backend) and
        /// its `Result` live in THIS frame, one service at a time, instead
        /// of five slots in the caller's.
        #[inline(never)]
        fn put_lc_srv(
            servers: &mut crate::lifecycle_services::LifecycleServiceServersBuilder,
            which: crate::lifecycle_services::LifecycleService,
            create: impl FnOnce() -> Result<session::RmwServiceServer, NodeError>,
        ) -> Result<(), NodeError> {
            servers.put(which, create()?);
            Ok(())
        }

        /// Issue 1587 — the ONE publisher the REP-2002 family claims,
        /// `~/transition_event`. Shaped like `create_lc_srv` beside it both
        /// because the naming rule is the same (node FQN + suffix) and
        /// because `check-infra-queryable-counts` counts the creation sites
        /// to hold `LIFECYCLE_SERVICE_PUBLISHERS` to them, exactly as it
        /// already holds `LIFECYCLE_SERVICE_QUERYABLES` to the five above.
        fn create_lc_pub<Msg: crate::rmw_type_registry::MessageForRmw>(
            session: &mut session::ConcreteSession,
            domain_id: u32,
            node_fqn: &str,
            namespace: &str,
            node_name: &str,
            suffix: &str,
            qos: QoSProfile,
        ) -> Result<session::RmwPublisher, NodeError> {
            // Issue 1293 — same rule as `create_lc_srv`: Cyclone needs the
            // `TransitionEvent` descriptor before it can create the topic.
            crate::rmw_type_registry::register_type::<Msg>()?;
            let mut name = heapless::String::<256>::new();
            name.push_str(node_fqn)
                .map_err(|_| NodeError::NameTooLong)?;
            name.push_str("/").map_err(|_| NodeError::NameTooLong)?;
            name.push_str(suffix).map_err(|_| NodeError::NameTooLong)?;
            let mut info = TopicInfo::new(
                &name,
                <Msg as nros_core::RosMessage>::TYPE_NAME,
                Msg::TYPE_HASH,
            )
            .with_domain(domain_id)
            .with_namespace(namespace)
            // Issue 2956 -- published through `session::publish_on_demand`
            // (`LifecycleRuntimeState::announce_transitions`).
            .with_on_demand(true)
            .with_runtime_created(true);
            if !node_name.is_empty() {
                info = info.with_node_name(node_name);
            }
            // Issue 2920 -- the runtime's own profile: fitted, never refused.
            let supported = Session::supported_qos_policies(&*session);
            let qos = super::node::fit_runtime_qos(qos, supported, "publisher", &name);
            session
                .create_publisher(&info, qos)
                .map_err(NodeError::Transport)
        }

        // Issues 2070 and 2968 -- the servers' allocation comes first and
        // each handle is written into it as it is created, so this frame
        // holds one handle at a time rather than five plus a copy of them.
        let mut servers = LifecycleServiceServers::try_builder()
            .ok_or(NodeError::Transport(TransportError::BadAlloc))?;
        put_lc_srv(&mut servers, LifecycleService::ChangeState, || {
            create_lc_srv::<ChangeState>(
                &mut self.session,
                self.domain_id,
                &node_fqn,
                ns,
                nn,
                "change_state",
            )
        })?;
        put_lc_srv(&mut servers, LifecycleService::GetState, || {
            create_lc_srv::<GetState>(
                &mut self.session,
                self.domain_id,
                &node_fqn,
                ns,
                nn,
                "get_state",
            )
        })?;
        put_lc_srv(&mut servers, LifecycleService::GetAvailableStates, || {
            create_lc_srv::<GetAvailableStates>(
                &mut self.session,
                self.domain_id,
                &node_fqn,
                ns,
                nn,
                "get_available_states",
            )
        })?;
        put_lc_srv(
            &mut servers,
            LifecycleService::GetAvailableTransitions,
            || {
                create_lc_srv::<GetAvailableTransitions>(
                    &mut self.session,
                    self.domain_id,
                    &node_fqn,
                    ns,
                    nn,
                    "get_available_transitions",
                )
            },
        )?;
        put_lc_srv(&mut servers, LifecycleService::TransitionGraph, || {
            create_lc_srv::<GetAvailableTransitions>(
                &mut self.session,
                self.domain_id,
                &node_fqn,
                ns,
                nn,
                "get_transition_graph",
            )
        })?;
        let servers = servers.finish();

        // Issue 1587 — REP-2002's communication interface is the five
        // services PLUS `~/transition_event`. VOLATILE, so it costs a
        // publisher slot and a liveliness token and NO queryable; see
        // `LIFECYCLE_SERVICE_PUBLISHERS` for the measurement that settled it.
        //
        // Issue 2968 -- out of line, so the publisher handle (~600 B on the
        // C backend) is a temporary of that frame, not of this one.
        #[inline(never)]
        fn lc_state_with_event_pub(
            servers: alloc::boxed::Box<LifecycleServiceServers>,
            session: &mut session::ConcreteSession,
            domain_id: u32,
            node_fqn: &str,
            namespace: &str,
            node_name: &str,
        ) -> Result<alloc::boxed::Box<LifecycleRuntimeState>, NodeError> {
            let te_handle = create_lc_pub::<nros_lifecycle_msgs::msg::TransitionEvent>(
                session,
                domain_id,
                node_fqn,
                namespace,
                node_name,
                crate::lifecycle_services::TRANSITION_EVENT_SUFFIX,
                crate::lifecycle_services::transition_event_qos(),
            )?;
            LifecycleRuntimeState::try_new_boxed(servers, te_handle)
                .ok_or(NodeError::Transport(TransportError::BadAlloc))
        }
        let mut state = lc_state_with_event_pub(
            servers,
            &mut self.session,
            self.domain_id,
            &node_fqn,
            ns,
            nn,
        )?;
        // RFC-0128 D3: the served node's publishers follow this machine from
        // now on. A zero-node image's machine has no node and gates nothing.
        if let Some(r) = served.and_then(|id| self.nodes.get(id.index())) {
            state
                .state_machine
                .bind_publish_gate(core::ptr::NonNull::from(&r.publish_gate));
        }
        self.lifecycle
            .try_reserve(1)
            .map_err(|_| NodeError::Transport(TransportError::BadAlloc))?;
        self.lifecycle
            .push(crate::lifecycle_services::LifecycleEntry {
                node: key,
                served_on: served,
                state,
            });

        Ok(())
    }

    /// The `~/transition_event` publisher, for the tests that assert what
    /// reached the wire. Not a public capability: the executor announces, and
    /// a second publisher on the same topic would be a second source of truth.
    /// Its only callers are the mock-session tests, which a `rmw-cffi` build
    /// does not compile.
    #[cfg(all(test, not(feature = "rmw-cffi")))]
    pub(crate) fn lifecycle_service_names(
        &self,
        node: Option<super::node_record::NodeId>,
    ) -> Option<[alloc::string::String; 5]> {
        self.lifecycle_entry(node)
            .map(|lc| lc.state.services.service_names())
    }

    /// The `~/transition_event` publisher (see above).
    #[cfg(all(test, not(feature = "rmw-cffi")))]
    pub(crate) fn lifecycle_transition_event_publisher(&self) -> Option<&session::RmwPublisher> {
        self.lifecycle_entry(None)
            .map(|lc| &lc.state.transition_event)
    }

    /// The single-machine view the executor-scoped accessors keep (RFC-0128
    /// D1): the machine registered on the executor's own identity, else the
    /// only machine there is. With several node machines and none on the
    /// identity it is `None`, because "the" machine is not defined; callers
    /// that know their node use the `_on` accessors.
    fn lifecycle_entry(
        &self,
        node: Option<super::node_record::NodeId>,
    ) -> Option<&crate::lifecycle_services::LifecycleEntry> {
        match node {
            Some(id) => self
                .lifecycle
                .iter()
                .find(|e| e.node == node)
                .or_else(|| self.lifecycle.iter().find(|e| e.served_on == Some(id))),
            None => self.lifecycle.iter().find(|e| e.node.is_none()).or(
                match self.lifecycle.as_slice() {
                    [only] => Some(only),
                    _ => None,
                },
            ),
        }
    }

    fn lifecycle_entry_mut(
        &mut self,
        node: Option<super::node_record::NodeId>,
    ) -> Option<&mut crate::lifecycle_services::LifecycleEntry> {
        let idx = match node {
            Some(id) => self
                .lifecycle
                .iter()
                .position(|e| e.node == node)
                .or_else(|| self.lifecycle.iter().position(|e| e.served_on == Some(id))),
            None => self
                .lifecycle
                .iter()
                .position(|e| e.node.is_none())
                .or_else(|| (self.lifecycle.len() == 1).then_some(0)),
        }?;
        self.lifecycle.get_mut(idx)
    }

    /// Mutable access to the lifecycle state machine, if registered.
    ///
    /// Used to register transition callbacks before spinning and to read the
    /// current state from application code.
    pub fn lifecycle_state_machine_mut(
        &mut self,
    ) -> Option<&mut crate::lifecycle::LifecyclePollingNodeCtx> {
        self.lifecycle_entry_mut(None)
            .map(|lc| &mut lc.state.state_machine)
    }

    /// `node`'s own lifecycle state machine, if it registered one
    /// (per-node lifecycle).
    pub fn lifecycle_state_machine_on_mut(
        &mut self,
        node: super::node_record::NodeId,
    ) -> Option<&mut crate::lifecycle::LifecyclePollingNodeCtx> {
        self.lifecycle_entry_mut(Some(node))
            .map(|lc| &mut lc.state.state_machine)
    }

    /// `node`'s own lifecycle state machine, if it registered one
    /// (per-node lifecycle).
    pub fn lifecycle_state_machine_on(
        &self,
        node: super::node_record::NodeId,
    ) -> Option<&crate::lifecycle::LifecyclePollingNodeCtx> {
        self.lifecycle_entry(Some(node))
            .map(|lc| &lc.state.state_machine)
    }

    /// Immutable access to the lifecycle state machine, if registered.
    pub fn lifecycle_state_machine(&self) -> Option<&crate::lifecycle::LifecyclePollingNodeCtx> {
        self.lifecycle_entry(None).map(|lc| &lc.state.state_machine)
    }

    /// Register a safe lifecycle node.
    ///
    /// Binds the five REP-2002 lifecycle services and wires each transition to
    /// the [`LifecycleCallbacks`](crate::lifecycle::LifecycleCallbacks) trait
    /// impl — the safe Rust counterpart to the C++ `nros::LifecycleNode`. No
    /// `unsafe` in user code; alloc-free (monomorphized trampolines).
    ///
    /// `node` must outlive this executor's lifecycle registration: the context
    /// pointer stored here is dereferenced on every transition until the
    /// executor is finalized. The executor spins single-threaded, so the
    /// `&mut node` reconstituted inside a callback is never aliased.
    pub fn register_lifecycle_node<T: crate::lifecycle::LifecycleCallbacks>(
        &mut self,
        node: &mut T,
    ) -> Result<(), NodeError> {
        use crate::lifecycle::{LifecycleCallbackSlot as Slot, trampolines};

        self.register_lifecycle_services()?;
        let sm = self
            .lifecycle_state_machine_mut()
            .ok_or(NodeError::NotInitialized)?;
        sm.set_context(node as *mut T as *mut core::ffi::c_void);
        sm.register(Slot::Configure, Some(trampolines::on_configure::<T>));
        sm.register(Slot::Activate, Some(trampolines::on_activate::<T>));
        sm.register(Slot::Deactivate, Some(trampolines::on_deactivate::<T>));
        sm.register(Slot::Cleanup, Some(trampolines::on_cleanup::<T>));
        sm.register(Slot::Shutdown, Some(trampolines::on_shutdown::<T>));
        sm.register(Slot::Error, Some(trampolines::on_error::<T>));
        Ok(())
    }

    /// [`register_lifecycle_node`](Self::register_lifecycle_node) for one
    /// node of several: the machine is `node`'s own, served
    /// under its name, and independent of every other node's.
    pub fn register_lifecycle_node_on<T: crate::lifecycle::LifecycleCallbacks>(
        &mut self,
        node_id: super::node_record::NodeId,
        node: &mut T,
    ) -> Result<(), NodeError> {
        use crate::lifecycle::{LifecycleCallbackSlot as Slot, trampolines};

        self.register_lifecycle_services_on(node_id)?;
        let sm = self
            .lifecycle_state_machine_on_mut(node_id)
            .ok_or(NodeError::NotInitialized)?;
        sm.set_context(node as *mut T as *mut core::ffi::c_void);
        sm.register(Slot::Configure, Some(trampolines::on_configure::<T>));
        sm.register(Slot::Activate, Some(trampolines::on_activate::<T>));
        sm.register(Slot::Deactivate, Some(trampolines::on_deactivate::<T>));
        sm.register(Slot::Cleanup, Some(trampolines::on_cleanup::<T>));
        sm.register(Slot::Shutdown, Some(trampolines::on_shutdown::<T>));
        sm.register(Slot::Error, Some(trampolines::on_error::<T>));
        Ok(())
    }

    /// The nodes that hold a lifecycle state machine, in registration order.
    /// `None` is the machine on the executor's own identity.
    pub fn lifecycle_machine_nodes(
        &self,
    ) -> impl Iterator<Item = Option<super::node_record::NodeId>> + '_ {
        self.lifecycle.iter().map(|e| e.node)
    }

    /// The node a generated entry names as
    /// managed, found by its final name and namespace.
    ///
    /// The namespace is compared without its leading and trailing `/`, so the
    /// model's `/` (root) and a node built with `""` or `/` are one namespace,
    /// as they are in the node's FQN.
    pub fn managed_node_id(
        &self,
        name: &str,
        namespace: &str,
    ) -> Option<super::node_record::NodeId> {
        let want = namespace.trim_matches('/');
        self.nodes
            .iter()
            .enumerate()
            .find(|(_, n)| {
                n.name.as_str() == name && n.namespace.as_str().trim_matches('/') == want
            })
            .map(|(index, _)| super::node_record::NodeId::from_raw(index as u8))
    }

    /// Make `node` a managed node: give it a
    /// machine, served under its own name, unless it already has one.
    ///
    /// "Already has one" is the component-declared case: a C++ component
    /// deriving `rclcpp_lifecycle::LifecycleNode` registers its own machine
    /// (with its callbacks) while it is constructed, and the launch file may
    /// also say `<lifecycle_node>`. Both say the same thing, so the existing
    /// machine is kept rather than refused.
    pub fn register_managed_node_on(
        &mut self,
        node: super::node_record::NodeId,
    ) -> Result<(), NodeError> {
        if self.lifecycle_state_machine_on(node).is_some() {
            return Ok(());
        }
        // Not through `register_lifecycle_services_on`: this machine is the
        // LAUNCH file's, not the code's, so a metadata probe must not record
        // it as a code-managed node (phase-554 W2.b). A plain node a launch
        // file marks would otherwise be managed under every other launch file.
        let (ns, nn) = self.node_identity(node)?;
        self.register_lifecycle_services_named(Some(node), &ns, &nn)
    }

    /// Drive `node`'s machine toward its boot `autostart`
    /// (0 none, 1 configure, 2 active).
    ///
    /// Each step runs only from the state it starts from (`configure` from
    /// `unconfigured`, `activate` from `inactive`), so a component that
    /// already drove its own machine is left where it put itself. A node
    /// with no machine has nothing to drive, so this returns `Ok`.
    ///
    /// # Safety
    /// The machine's registered transition callbacks run here; the caller
    /// must keep them and their context valid (as for
    /// [`LifecyclePollingNodeCtx::trigger_transition`](crate::lifecycle::LifecyclePollingNodeCtx::trigger_transition)).
    pub unsafe fn drive_lifecycle_autostart_on(
        &mut self,
        node: super::node_record::NodeId,
        autostart: u8,
    ) -> Result<(), crate::lifecycle::LifecycleError> {
        use crate::{LifecycleState, LifecycleTransition};
        let Some(sm) = self.lifecycle_state_machine_on_mut(node) else {
            return Ok(());
        };
        if autostart >= 1 && sm.state() == LifecycleState::Unconfigured {
            // SAFETY: forwarded through this function's contract.
            unsafe { sm.trigger_transition(LifecycleTransition::Configure) }?;
        }
        if autostart >= 2 && sm.state() == LifecycleState::Inactive {
            // SAFETY: forwarded through this function's contract.
            unsafe { sm.trigger_transition(LifecycleTransition::Activate) }?;
        }
        Ok(())
    }

    /// Per-node lifecycle ("the code decides, as in ROS 2") —
    /// drive every node whose own code registered a lifecycle machine to
    /// `autostart`, in node-table order, and return how many were driven.
    ///
    /// This is a self-bringup's whole managed set: it has no launch file to
    /// mark a node, so a node is managed exactly when its component made it a
    /// lifecycle node. A node with no machine is plain and is left alone;
    /// nothing is inferred from which node was built first.
    ///
    /// # Safety
    /// As [`drive_lifecycle_autostart_on`](Self::drive_lifecycle_autostart_on).
    pub unsafe fn drive_code_managed_autostart(
        &mut self,
        autostart: u8,
    ) -> Result<usize, crate::lifecycle::LifecycleError> {
        let mut driven = 0;
        for index in 0..self.nodes.len() {
            let node = super::node_record::NodeId::from_raw(index as u8);
            if self.lifecycle_state_machine_on(node).is_none() {
                continue;
            }
            // SAFETY: forwarded through this function's contract.
            unsafe { self.drive_lifecycle_autostart_on(node, autostart) }?;
            driven += 1;
        }
        Ok(driven)
    }
}

// ============================================================================
// phase-446 W6 -- the contract's declared parameters (cfg param-services)
// ============================================================================

#[cfg(feature = "param-store")]
impl<'s> Executor<'s> {
    /// Hand the executor the parameters each node's contract declares.
    ///
    /// The entry calls this before any node registers. It only RECORDS the
    /// table: the check runs where an application declares a parameter (the
    /// `nros` node runtime), not in [`Self::declare_parameter_on`], because
    /// that funnel also carries the launch seed, whose value type is still
    /// inferred from text and was already held to the contract by the
    /// resolver.
    pub fn set_declared_params(&mut self, declared: nros_params::DeclaredParams) {
        self.declared_params = declared;
    }

    /// The table [`Self::set_declared_params`] recorded (empty by default).
    pub fn declared_params(&self) -> nros_params::DeclaredParams {
        self.declared_params
    }
}

// ============================================================================
// Parameter declaration API (cfg param-services)
// ============================================================================

#[cfg(feature = "param-store")]
impl<'s> Executor<'s> {
    /// Issue 2670 -- tell a metadata probe that Rust code declared a parameter
    /// through one of this crate's own declaration routes. Called by those
    /// four routes only (see
    /// [`ObservedParameterDeclare`](super::registration_observer::ObservedParameterDeclare)),
    /// before the store answers. Compiles to nothing without
    /// `registration-observer`.
    #[inline]
    #[cfg_attr(not(feature = "registration-observer"), allow(unused_variables))]
    pub(crate) fn observe_code_parameter_declare(
        &self,
        node: super::node_record::NodeId,
        name: &str,
        value: Option<&nros_params::ParameterValue>,
        parameter_type: nros_params::ParameterType,
    ) {
        #[cfg(feature = "registration-observer")]
        if let Some(record) = self.nodes.get(node.index()) {
            super::registration_observer::observe_parameter_declare(
                super::registration_observer::ObservedParameterDeclare {
                    node_name: record.name.as_str(),
                    node_namespace: record.namespace.as_str(),
                    name,
                    value,
                    parameter_type,
                },
            );
        }
    }

    // Issue 2964.
    /// Tell a metadata probe that `node` opted into undeclared parameters, so
    /// its recorded declarations are a floor, not a count. Compiles to nothing
    /// without `registration-observer`.
    #[inline]
    #[cfg_attr(not(feature = "registration-observer"), allow(unused_variables))]
    pub(crate) fn observe_undeclared_parameters(&self, node: super::node_record::NodeId) {
        #[cfg(feature = "registration-observer")]
        if let Some(record) = self.nodes.get(node.index()) {
            super::registration_observer::observe_undeclared_parameters(
                super::registration_observer::ObservedUndeclaredParameters {
                    node_name: record.name.as_str(),
                    node_namespace: record.namespace.as_str(),
                },
            );
        }
    }

    /// Build the parameter STORE and register no service.
    ///
    /// What an image declaring the `params` axis (and not `param_services`)
    /// calls ahead of its nodes: launch seeds and `declare_parameter` land in
    /// the store, and `ros2 param` reaches none of it, because no queryable
    /// was created. The primary node's `use_sim_time` placeholder is seeded
    /// as it is for a served store; nothing can SET it here, which is the
    /// axis' stated limit.
    ///
    /// Idempotent, and a later [`Self::register_parameter_services`] keeps
    /// this store and adds the six services on top of it.
    pub fn register_parameter_store(&mut self) -> Result<(), NodeError> {
        if self.ensure_parameter_store() {
            Ok(())
        } else {
            Err(NodeError::Transport(TransportError::BadAlloc))
        }
    }

    /// Issue 0745 — lazily create the parameter STORE (no services yet).
    /// Launch-param seeding runs before any node is constructed; the six
    /// service servers attach later in `register_parameter_services`,
    /// which preserves this store.
    /// `true` when the store exists afterwards. `false` only when the platform
    /// heap refused its allocation (issue 1706), which is reported once, here,
    /// with the size it asked for.
    fn ensure_parameter_store(&mut self) -> bool {
        if self.params.is_none() {
            if self.param_store_refused {
                return false;
            }
            let Some(state) = Self::new_param_state(
                core::mem::take(&mut self.param_slots),
                core::mem::take(&mut self.param_home),
            ) else {
                self.param_store_refused = true;
                report_parameter_store_refused();
                return false;
            };
            self.params = Some(state);
            // phase-430 W2 — the executor's implicit PRIMARY node exists the
            // moment the store does, whether or not a node record has been
            // built yet, so it is seeded here. The other node keys are seeded
            // in `reconcile_parameter_services`, as each one's set of six goes
            // up.
            self.seed_use_sim_time_default(super::node_record::NodeId::PRIMARY);
        }
        true
    }

    /// phase-430 W2 — declare `use_sim_time = false`, as rclcpp does on EVERY
    /// node.
    ///
    /// Upstream auto-declares the parameter in `rclcpp::Node`'s constructor, so
    /// `ros2 param list` shows it and `ros2 param set <node> use_sim_time true`
    /// reaches a node whose author never wrote a line about simulated time.
    /// Ours honoured the parameter only if the APP had declared it: the store
    /// refuses an undeclared set (`allow_undeclared` is false), so the runtime
    /// switch worked on exactly the nodes that least needed it.
    ///
    /// The seed is a PLACEHOLDER, tracked by `ParamState::sim_time_seeded`,
    /// because the store refuses a duplicate name: without that flag, seeding
    /// here would turn an application's own `declare_parameter("use_sim_time",
    /// Bool(true))` into a refusal and the auto-declared default would silently
    /// beat the app. `yield_seeded_use_sim_time` steps the placeholder aside
    /// for the first real declaration, whatever value or descriptor it carries.
    ///
    /// PER NODE, both here and in the flag. phase-426 keyed the store and the
    /// six services by node, so "every node" is now literally expressible and
    /// this is where it is said: `ensure_parameter_store` seeds the executor's
    /// implicit PRIMARY, and `reconcile_parameter_services` seeds each further
    /// node key as its set of six goes up — which is exactly the set of nodes a
    /// `ros2 param set <node> use_sim_time true` can reach.
    ///
    /// It deliberately does NOT go through `note_reserved_parameter`, so
    /// `sim_time_stated` stays false: an auto-declared default is not a
    /// STATEMENT by anyone. Recording it as one would make every executor with
    /// parameter services write `set_active(false)` onto a PROCESS-GLOBAL gate
    /// on its first spin — switching off a simulated clock another executor in
    /// the same image installed, which is exactly the collision
    /// `sim_time_stated` was added for (issue 1104). That property is per node
    /// too: seeding N nodes must still be N statements by nobody.
    ///
    /// Gated on `sim-time` as well as `param-services`: an image that cannot
    /// act on the parameter should not advertise it, because a settable knob
    /// that does nothing is worse than an absent one.
    fn seed_use_sim_time_default(&mut self, node: super::node_record::NodeId) {
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if let Some(params) = self.params.as_deref_mut()
            && let Some(seeded) = params.sim_time_seeded.get_mut(node.index())
            // Issue 2815 -- written into its slot: a `ParameterValue::Bool`
            // passed by value is ~8 KiB of this frame, and this runs on the
            // registration path of every node.
            && params.server.declare_with(
                node.into(),
                crate::time_source::USE_SIM_TIME_PARAM,
                &mut |slot| *slot = nros_params::ParameterValue::Bool(false),
            )
        {
            *seeded = true;
        }
        let _ = node;
    }

    /// phase-430 W2 — step the seeded `use_sim_time` aside for an application
    /// that declares it itself on `node`. Returns whether it did.
    ///
    /// The app's declaration must WIN — its own default, its own descriptor —
    /// and a declaration is refused when the name is already taken, so the
    /// placeholder has to leave before the real one arrives. Only ever the
    /// placeholder: once a real declaration has landed the flag is false and a
    /// second declaration is refused exactly as it was before W2.
    ///
    /// Only ever THIS node's placeholder, too: an app that names
    /// `use_sim_time` on one node of an image has said nothing about the
    /// others, and their seeds stay placeholders for whoever declares next.
    fn yield_seeded_use_sim_time(&mut self, node: super::node_record::NodeId, name: &str) -> bool {
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if name == crate::time_source::USE_SIM_TIME_PARAM
            && let Some(params) = self.params.as_deref_mut()
            && let Some(seeded) = params.sim_time_seeded.get_mut(node.index())
            && core::mem::replace(seeded, false)
        {
            return params.server.remove(node.into(), name);
        }
        let _ = (node, name);
        false
    }

    /// The HEAP home for the parameter slot table, used only when the
    /// executor's backing carved none.
    ///
    /// phase-382 W2' — `ParameterServer` no longer OWNS its slots; it borrows
    /// a caller-placed [`nros_params::ParameterTable`]. phase-382 W3' carves
    /// that table out of the caller's executor backing whenever the build
    /// KNOWS the image builds a store ([`ExecutorSizing::params`](super::storage::ExecutorSizing::params), from
    /// `nros_params::IMPLIED_STORE_SLOTS`); this function is what remains for a
    /// store the build could not see — one reached only from application
    /// code — and for an executor opened with a sizing that carves none. It
    /// makes a single heap allocation, leaked, one per such executor that
    /// touches parameters. The leak is what buys the `'static`
    /// the borrow needs without making `ParamState` self-referential (a
    /// `ParamState` that owned the storage AND a server borrowing it is not
    /// expressible), and it is bounded — `ensure_parameter_store` runs this
    /// at most once per executor.
    ///
    /// Issue 0756 — the placement dance is still here because the SIZE is
    /// still here; it only moved off `ParameterServer` and onto
    /// `ParameterStorage`. That storage is 285,184 bytes at the default
    /// `MAX_PARAMETERS=32` and 2,281,472 at 256 (`ParameterValue` is sized by
    /// its `StringArray` variant, so every slot costs ~8.5 KiB regardless of
    /// what it holds). `Box::new(ParameterStorage::new())` materialises all of
    /// that on the caller's stack before copying it into the allocation,
    /// because Rust has no placement-new. On the Zephyr lane that silently
    /// overran the thread stack: an image built with 256 slots boots to
    /// `dds_create_participant` and hangs with no fault and no output, while
    /// 32 — which fits the 512 KiB main stack the cyclonedds snippet asks for
    /// — runs clean. Initialising through the allocation bounds the largest
    /// stack temporary at one slot, so the knob no longer decides whether boot
    /// survives.
    ///
    /// Issue 1706 -- FALLIBLE. This is the one allocation every parameter
    /// declaration reaches, in every language and on every RTOS, and it is the
    /// largest single request most images make. `Box::new_uninit` sent a
    /// failure to the OOM handler: Zephyr printed `HEAP EXHAUSTED` and died in
    /// issue 0589's recursion, FreeRTOS heap_4 hung in `MALLOC FAILED`. Every
    /// caller already has a refusal to return (`declare_parameter` is a
    /// `bool`), so the failure is now one, named by
    /// [`report_parameter_store_refused`] with the size it asked for.
    ///
    /// Issue 1812 -- `alloc` only. Without a heap there is no fallback, and
    /// the store is the carved one or none (see `new_param_state`).
    #[cfg(feature = "alloc")]
    fn leak_parameter_storage() -> Option<nros_params::ParameterTable<'static>> {
        #[cfg(all(test, feature = "alloc"))]
        if RefuseParameterStore::armed() {
            return None;
        }
        let mut uninit = nros_rmw::fallible::try_box_uninit::<nros_params::ParameterStorage>()?;
        // Safety: `try_box_uninit` gives a correctly-sized, correctly-aligned
        // allocation for exactly this type, and `init_in_place` writes every
        // slot exactly once before `assume_init` observes it.
        unsafe {
            nros_params::ParameterStorage::init_in_place(uninit.as_mut_ptr());
            Some(alloc::boxed::Box::leak(uninit.assume_init()).as_table())
        }
    }

    /// Build the executor's `ParamState`.
    ///
    /// phase-382 W3' — `carved` are the backing's store slots: non-empty, they
    /// ARE the store and the heap is not asked; empty, the store falls back to
    /// [`leak_parameter_storage`](Self::leak_parameter_storage).
    ///
    /// Issue 1812 — and `home` is the services' carved region, which the
    /// backing places on the same condition: non-empty, the state, its service
    /// sets, the buffer pair and the staging slot are built IN it and nothing
    /// here allocates. Otherwise the state is one heap allocation, initialised
    /// in place (`ParamState::try_boxed` — it is several KiB now, so never a
    /// by-value `Box::new`). Without `alloc` that fallback does not exist and
    /// an executor whose backing carved nothing gets `None`, which every caller
    /// reports as the named refusal (`report_parameter_store_refused`).
    fn new_param_state(
        carved: &'s mut [MaybeUninit<nros_params::ParameterSlot>],
        home: &'s mut [MaybeUninit<super::storage::ParamHome>],
    ) -> Option<crate::param_store::Placed<'s, crate::param_store::ParamState<'s>>> {
        let table = if carved.is_empty() {
            #[cfg(feature = "alloc")]
            {
                Self::leak_parameter_storage()?
            }
            #[cfg(not(feature = "alloc"))]
            {
                return None;
            }
        } else {
            // Said once per store, so a boot log answers "where did the store
            // come from" without a debugger: issue 1706's measurements were
            // all heap-peak arithmetic, and this line is the direct answer.
            nros_log::log_info!(
                nros_log::get_logger("nros"),
                "parameter store: {} slots ({} B) + {} ({} B) carved from the executor backing",
                carved.len(),
                core::mem::size_of_val(carved),
                // Issue 1897 -- the home is the store's state, plus the
                // services' sets and buffers only where they are compiled.
                if cfg!(feature = "param-services") {
                    "state and services"
                } else {
                    "state"
                },
                core::mem::size_of_val(home)
            );
            nros_params::ParameterTable::init_in(carved)
        };
        let server = nros_params::ParameterServer::new_in(table);
        match home.first_mut() {
            Some(home) => Some(crate::param_store::ParamHome::init_in(home, server)),
            #[cfg(feature = "alloc")]
            None => crate::param_store::ParamState::try_boxed(server),
            #[cfg(not(feature = "alloc"))]
            None => None,
        }
    }

    /// Install `-p` / `--params-file` parameter overrides.
    ///
    /// They are applied when a parameter is DECLARED: the declaration's value
    /// is replaced by the override's, typed by it (~~`apply_argv_param_override`~~).
    /// So an override reaches a parameter on every road that declares through
    /// this executor — C, C++ and Rust — including the launch file's baked
    /// values, which the generated entry declares through the same seam.
    ///
    /// That makes argv WIN over a launch-baked parameter, the opposite of the
    /// remap tiers, deliberately: overriding a baked value at run time without
    /// a rebuild is what the launch-tree orchestration asks for ("a runtime override has
    /// identical effect to a `set_parameter` request after boot"), and upstream
    /// agrees — a launch file's parameters reach the node as command-line
    /// arguments themselves, where the later one wins.
    ///
    /// Overrides accumulate in argv order and the LAST one that matches a
    /// declaration wins, as rcl's do. A `node:` override matches the node of
    /// that NAME; one without matches every node.
    ///
    /// Fails only when the parameter store could not be allocated,
    /// in which case nothing is installed.
    #[cfg(feature = "alloc")]
    pub fn install_argv_params<'p, I>(&mut self, params: I) -> Result<usize, NodeError>
    where
        I: IntoIterator<Item = crate::ros_args::ParamArg<'p>>,
    {
        if !self.ensure_parameter_store() {
            return Err(NodeError::Transport(TransportError::BadAlloc));
        }
        let Some(state) = self.params.as_deref_mut() else {
            return Err(NodeError::Transport(TransportError::BadAlloc));
        };
        let mut n = 0;
        for p in params {
            state
                .argv_overrides
                .push(crate::param_store::ArgvParamOverride {
                    node: p.node.map(alloc::string::String::from),
                    name: alloc::string::String::from(p.name),
                    value: alloc::string::String::from(p.value),
                });
            n += 1;
        }
        Ok(n)
    }

    /// The `-p` / `--params-file` overrides that apply to `node`, one per
    /// name — issue 2057, for rclcpp's
    /// `NodeParametersInterface::get_parameter_overrides()`.
    ///
    /// The selection is the one a declaration makes
    /// (`argv_param_override`): the LAST override of a name that applies
    /// wins, and a `node:` override applies only to the node of that name.
    /// Each text is typed as a declaration with no default types it (bool,
    /// integer, double, then string), because a listing has no declared type
    /// to follow. An override no type accepts (a string past the store's
    /// bound) is left out. Yields in argv order of the winning override.
    #[cfg(all(feature = "param-store", feature = "alloc"))]
    pub(crate) fn argv_param_overrides_on(
        &self,
        node: super::node_record::NodeId,
    ) -> impl Iterator<Item = (&str, nros_params::ParameterValue)> + '_ {
        let node_name = self.node(node).map(|r| r.name.as_str()).unwrap_or("");
        let list: &[crate::param_store::ArgvParamOverride] = self
            .params
            .as_deref()
            .map(|s| s.argv_overrides.as_slice())
            .unwrap_or(&[]);
        let applies = move |o: &crate::param_store::ArgvParamOverride| {
            o.node.as_deref().is_none_or(|n| n == node_name)
        };
        list.iter()
            .enumerate()
            .filter(move |(i, o)| {
                applies(o) && !list[i + 1..].iter().any(|l| l.name == o.name && applies(l))
            })
            .filter_map(|(_, o)| {
                typed_param_override(&o.value, &nros_params::ParameterValue::NotSet)
                    .map(|v| (o.name.as_str(), v))
            })
    }

    /// [`argv_param_overrides_on`](Self::argv_param_overrides_on), one call of
    /// `f` per override with the typed value BORROWED (issue 2104). An
    /// iterator hands each ~8 KiB value out by value through its `next`
    /// frame and then into the caller's; here ONE value is refilled per
    /// override (issue 2118), which took `nros_cpp_node_list_param_overrides`
    /// from 17.3 KiB to 9.0 KiB on Cortex-M3.
    #[cfg(all(feature = "param-store", feature = "alloc"))]
    pub(crate) fn for_each_argv_param_override_on(
        &self,
        node: super::node_record::NodeId,
        mut f: impl FnMut(&str, &nros_params::ParameterValue),
    ) -> usize {
        let node_name = self.node(node).map(|r| r.name.as_str()).unwrap_or("");
        let list: &[crate::param_store::ArgvParamOverride] = self
            .params
            .as_deref()
            .map(|s| s.argv_overrides.as_slice())
            .unwrap_or(&[]);
        let applies = |o: &crate::param_store::ArgvParamOverride| {
            o.node.as_deref().is_none_or(|n| n == node_name)
        };
        // Issue 2118 -- ONE value for the whole walk, refilled per override.
        let mut value = nros_params::ParameterValue::NotSet;
        let mut n = 0;
        for (i, o) in list.iter().enumerate() {
            if !applies(o) || list[i + 1..].iter().any(|l| l.name == o.name && applies(l)) {
                continue;
            }
            if typed_param_override_into(&o.value, &nros_params::ParameterValue::NotSet, &mut value)
            {
                f(o.name.as_str(), &value);
                n += 1;
            }
        }
        n
    }

    /// Issue 2070 — does an argv override name this parameter? The cheap
    /// question [`declare_parameter_on_ref`](Self::declare_parameter_on_ref)
    /// asks before it enters the frame that types one.
    #[cfg(not(feature = "alloc"))]
    fn has_argv_param_override(&self, _node: super::node_record::NodeId, _name: &str) -> bool {
        false
    }

    #[cfg(feature = "alloc")]
    fn has_argv_param_override(&self, node: super::node_record::NodeId, name: &str) -> bool {
        let Some(state) = self.params.as_deref() else {
            return false;
        };
        if state.argv_overrides.is_empty() {
            return false;
        }
        let node_name = self.node(node).map(|r| r.name.as_str()).unwrap_or("");
        state
            .argv_overrides
            .iter()
            .any(|o| o.name == name && o.node.as_deref().is_none_or(|n| n == node_name))
    }

    /// The text of the last argv override that names `name` on `node`, or
    /// `None` when no override applies and the declared default stands.
    ///
    /// The caller types it by the declaration and applies it in place
    /// (`ParamOverride`). One whose text does not parse as the declared type
    /// is NOT applied: the caller logs it at error severity, naming the
    /// parameter, the text and the type, and the declared default stands
    /// (RFC-0015 §9.6 — "log + ignore, never panic"). An array-typed
    /// declaration takes no override yet.
    ///
    /// Issue 2968 -- the TEXT, cloned, rather than a typed value: the typed
    /// one was a ~8 KiB `ParameterValue` in the declaring frame (issues
    /// 2104/2118 had already taken it from three to one), and the clone frees
    /// the store to be borrowed for the slot the override is written into.
    #[cfg(feature = "alloc")]
    fn argv_param_override_text(
        &self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> Option<alloc::string::String> {
        let state = self.params.as_deref()?;
        if state.argv_overrides.is_empty() {
            return None;
        }
        let node_name = self.node(node).map(|r| r.name.as_str()).unwrap_or("");
        state
            .argv_overrides
            .iter()
            .rev()
            .find(|o| o.name == name && o.node.as_deref().is_none_or(|n| n == node_name))
            .map(|o| o.value.clone())
    }

    /// The argv override of `name` on `node`, typed by `declared` and written
    /// into `out`; `true` when one applied. For a declaration whose value the
    /// caller already holds (the descriptor path) — a plain declaration
    /// applies its override in the store slot instead
    /// ([`declare_parameter_overridden`](Self::declare_parameter_overridden)).
    ///
    /// An override whose text does not parse as the declared type is NOT
    /// applied: it is logged at error severity and `out` is left untouched,
    /// so the declared default stands (RFC-0015 §9.6).
    #[cfg(feature = "alloc")]
    fn argv_param_override(
        &self,
        node: super::node_record::NodeId,
        name: &str,
        declared: &nros_params::ParameterValue,
        out: &mut nros_params::ParameterValue,
    ) -> bool {
        let Some(text) = self.argv_param_override_text(node, name) else {
            return false;
        };
        let typed = typed_param_override_into(&text, declared, out);
        if !typed {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "parameter override `{}:={}` is not a {:?}; the declared default stands",
                name,
                text,
                declared.param_type()
            );
        }
        typed
    }

    /// Issue 1812 -- argv overrides are a hosted-edge input installed
    /// through `install_argv_params`, which is `alloc`-only.
    #[cfg(not(feature = "alloc"))]
    fn argv_param_override(
        &self,
        _node: super::node_record::NodeId,
        _name: &str,
        _declared: &nros_params::ParameterValue,
        _out: &mut nros_params::ParameterValue,
    ) -> bool {
        false
    }

    /// Declare a parameter with a value on the executor's PRIMARY node.
    ///
    /// The store is keyed by node, and this is the spelling for
    /// the executor's implicit primary node (`NodeId::PRIMARY`), which is the
    /// identity `register_parameter_services` publishes and the one every
    /// single-node entry means. Name a different node with
    /// [`declare_parameter_on`](Self::declare_parameter_on).
    ///
    /// `#[must_use]`, for the reason `[[nodiscard]]` went on
    /// C++'s `Result`: the `else { false }` arm is silently discarded at a
    /// call site that drops the value, and `Node::logger` two files over
    /// already carries the attribute — so this was inconsistency, not house
    /// style. A declare that failed and was ignored is a parameter the program
    /// believes it has.
    #[must_use]
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.declare_parameter::<T>(name).default(value).mandatory()` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn declare_parameter(&mut self, name: &str, value: nros_params::ParameterValue) -> bool {
        let node = super::node_record::NodeId::PRIMARY;
        self.observe_code_parameter_declare(node, name, Some(&value), value.param_type());
        self.declare_parameter_on(node, name, value)
    }

    /// Declare a parameter with a value on a named node.
    ///
    /// `#[must_use]` for the reason [`declare_parameter`](Self::declare_parameter)
    /// carries it: issue 1257's two dropped results moved to THIS method when
    /// they were fixed, so the attribute on the wrapper alone guarded nothing
    /// a launch-seed site could still drop.
    #[must_use]
    pub(crate) fn declare_parameter_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: nros_params::ParameterValue,
    ) -> bool {
        self.declare_parameter_on_ref(node, name, &value)
    }

    // Issue 2969.
    /// Declare `name` on `node` from a LAUNCH file: the value an entry seeds
    /// before the node's code runs. It is declared like any value, then
    /// marked, so the code's first declaration of the name adopts it
    /// ([`adopt_launch_seed_on`](Self::adopt_launch_seed_on)) rather than being
    /// refused as a duplicate. Every seeding path calls this (the Rust board
    /// entry, the Rust probe, nros-cpp's seed for C and C++ entries).
    #[must_use]
    pub(crate) fn seed_launch_parameter_on_ref(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: &nros_params::ParameterValue,
    ) -> bool {
        if !self.declare_parameter_on_ref(node, name, value) {
            return false;
        }
        if let Some(params) = self.params.as_deref_mut() {
            params.server.mark_launch_seed(node.into(), name);
        }
        true
    }

    // Issue 2992.
    /// [`seed_launch_parameter_on_ref`](Self::seed_launch_parameter_on_ref)
    /// from the launch file's TEXT, parsed straight into the store's slot
    /// (`ParameterServer::seed_launch_text`), so the seeding caller holds no
    /// ~8 KiB `ParameterValue` in its frame. `None` when there is no store.
    pub(crate) fn seed_launch_text_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        text: &str,
    ) -> Option<Result<bool, nros_params::LaunchSeedError>> {
        Some(
            self.params
                .as_deref_mut()?
                .server
                .seed_launch_text(node.into(), name, text),
        )
    }

    // Issue 2969.
    /// The code declares `name` on `node` as `param_type`: adopt its launch
    /// seed if it has one (see `ParameterServer::adopt_launch_seed`). `None`
    /// when there is none, or no store: declare as usual.
    pub(crate) fn adopt_launch_seed_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        param_type: nros_params::ParameterType,
        descriptor: Option<&nros_params::ParameterDescriptor>,
    ) -> Option<Result<(), nros_params::DeclarationError>> {
        self.params.as_deref_mut()?.server.adopt_launch_seed(
            node.into(),
            name,
            param_type,
            descriptor,
        )
    }

    /// [`declare_parameter_on`](Self::declare_parameter_on), borrowing the
    /// value — issue 2070, and THE declare path the by-value spelling forwards
    /// to. A `ParameterValue` is ~8 KiB at the default capacities, and moving
    /// it through each frame of the declare path cost ~57 KiB of stack for one
    /// `declare_parameter<double>` (aarch64; ~67 KiB on Cortex-M3). Borrowed,
    /// it is copied once, into its slot.
    #[must_use]
    pub(crate) fn declare_parameter_on_ref(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: &nros_params::ParameterValue,
    ) -> bool {
        self.declare_parameter_on_with(node, name, &mut |slot| slot.assign_from(value))
    }

    /// [`declare_parameter_on_ref`](Self::declare_parameter_on_ref) with the
    /// declared value written straight into its store slot by `fill` -- issue
    /// 2968, and THE declare path the borrowing spelling forwards to.
    ///
    /// Even a borrowed value needs a ~8 KiB `ParameterValue` in some caller's
    /// frame. A declaration whose default the caller can WRITE (the
    /// declarative runtime's source default, a scalar) holds none: `fill`
    /// runs once, on the slot, and only when the name is free and a slot is.
    /// A matching argv override is then applied to that slot in place.
    #[must_use]
    pub(crate) fn declare_parameter_on_with(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        fill: &mut dyn FnMut(&mut nros_params::ParameterValue),
    ) -> bool {
        self.ensure_parameter_store();
        // The argv override is a hosted-edge input and rare; its frame (which
        // holds the override's text) is entered only when one applies.
        if self.has_argv_param_override(node, name) {
            return self.declare_parameter_overridden(node, name, fill);
        }
        self.declare_parameter_resolved(node, name, fill)
    }

    /// Issue 2070 — the override branch of
    /// [`declare_parameter_on_with`](Self::declare_parameter_on_with), in its
    /// own frame.
    ///
    /// Issue 2968 -- the override is applied to the declared value IN its
    /// slot, so this frame holds the override's text and no `ParameterValue`
    /// (it held a second, typed one: 8,376-8,720 B on Cortex-A7/M3). An
    /// override the declared type refuses leaves the slot as `fill` wrote it
    /// and is logged, as before; it is decided only when the declaration
    /// gets a slot, since a refused declaration has nothing to override.
    #[cfg(feature = "alloc")]
    #[inline(never)]
    fn declare_parameter_overridden(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        fill: &mut dyn FnMut(&mut nros_params::ParameterValue),
    ) -> bool {
        let Some(text) = self.argv_param_override_text(node, name) else {
            return self.declare_parameter_resolved(node, name, fill);
        };
        let mut refused = None;
        let accepted = self.declare_parameter_resolved(node, name, &mut |slot| {
            fill(slot);
            let declared = slot.param_type();
            match ParamOverride::typed(&text, declared) {
                Some(typed) => typed.write(slot),
                None => refused = Some(declared),
            }
        });
        if let Some(declared) = refused {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "parameter override `{}:={}` is not a {:?}; the declared default stands",
                name,
                text,
                declared
            );
        }
        accepted
    }

    /// Without `alloc` there are no argv overrides (issue 1812), so
    /// `has_argv_param_override` never routes here.
    #[cfg(not(feature = "alloc"))]
    fn declare_parameter_overridden(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        fill: &mut dyn FnMut(&mut nros_params::ParameterValue),
    ) -> bool {
        self.declare_parameter_resolved(node, name, fill)
    }

    /// The store write and the reserved-name hook, for a value `fill` writes
    /// with its argv override (if any) already applied.
    fn declare_parameter_resolved(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        fill: &mut dyn FnMut(&mut nros_params::ParameterValue),
    ) -> bool {
        // phase-430 W2 — an application declaring `use_sim_time` itself wins
        // over the auto-declared default, so the placeholder leaves first.
        let yielded = self.yield_seeded_use_sim_time(node, name);
        let accepted = match &mut self.params {
            Some(params) => params.server.declare_with(node.into(), name, fill),
            None => false,
        };
        if yielded && !accepted {
            // The app's own declaration was refused on its own terms (a full
            // store, an ill-formed range). Put the rclcpp default back rather
            // than leaving the name undeclared — that is a state neither the
            // app nor upstream asked for, and it would silently un-do W2 for
            // this node.
            self.seed_use_sim_time_default(node);
        }
        // phase-425 W3b — `use_sim_time` is RESERVED, exactly as in ROS 2: its
        // value is not a value the app reads, it is the switch that attaches the
        // time source. This is the one seam every language funnels through
        // (`nros::main!`'s launch bakes via `apply_param_services`, nros-c's
        // the rclc parameter server's `declare`, nros-cpp's `params_shim`), so hooking it
        // here covers all of them instead of once per entry path.
        //
        // phase-430 W3 / issue 1202 — the hook runs AFTER the store's verdict
        // and only on acceptance. It used to run first and unconditionally, so
        // a re-declaration the store REFUSES (the name is already there) still
        // flipped the switch: the store kept `use_sim_time = true` while the
        // `/clock` source detached, leaving an executor with sim time recorded
        // as on and no source attached, which is neither of the two states the
        // parameter can name.
        if accepted {
            self.note_reserved_parameter(name);
        }
        accepted
    }

    /// Say, at ERROR, why the store refused to declare `name` on `node`, and
    /// whether the reason was a FULL store.
    ///
    /// For a caller whose declaration came back refused and whose name is
    /// still absent afterwards (an "already declared" answer is not a refusal).
    /// Returns `true` when every slot of the store was taken, so the caller
    /// can answer its own language's "full" code.
    ///
    /// The line names the node, the parameter, the store's capacity and the
    /// knob that sizes it in every spelling a user writes, because the value a
    /// launch file or YAML gave this parameter is not applied, and a node that
    /// runs anyway runs on numbers its launch file does not state.
    #[cold]
    #[inline(never)]
    pub(crate) fn report_parameter_refused(
        &self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> bool {
        // GitHub #4018: the C++ facade used to return the code default here
        // with no word, so a controller ran on compiled gains.
        // A launch seed lands on a node that is not built yet, so the table
        // may have no row for it; the index is then all there is to name.
        let mut fqn = heapless::String::<256>::new();
        match self.nodes.get(node.index()) {
            Some(r) => match crate::names::fully_qualified_name(&r.name, &r.namespace) {
                Ok(f) => {
                    let _ = fqn.push_str(f.as_str());
                }
                Err(()) => {
                    let _ = fqn.push_str(&r.name);
                }
            },
            None => {
                let _ = core::fmt::Write::write_fmt(
                    &mut fqn,
                    format_args!("node index {}", node.raw()),
                );
            }
        }
        let Some(params) = self.params.as_ref() else {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "node \"{}\": parameter \"{}\" not declared: this image has no parameter \
                 store.",
                fqn.as_str(),
                name
            );
            return false;
        };
        let capacity = params.server.capacity();
        if params.server.is_full() {
            // Three records, each short enough for the smallest log buffer:
            // one long line is cut where the knob's name is.
            let logger = nros_log::get_logger("nros");
            nros_log::log_error!(
                logger,
                "node \"{}\": parameter \"{}\" not declared: the parameter store is full \
                 ({} slots, all nodes). Its launch/YAML value is not applied.",
                fqn.as_str(),
                name,
                capacity
            );
            nros_log::log_error!(logger, "{}", nros_params::STORE_SIZE_KNOB);
            nros_log::log_error!(logger, "{}", nros_params::STORE_SIZE_DERIVED);
            return true;
        }
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "node \"{}\": parameter \"{}\" not declared: the parameter store ({} slots, \
             not full) refused it. Is the name over NROS_PARAMS_MAX_NAME_BYTES?",
            fqn.as_str(),
            name,
            capacity
        );
        false
    }

    /// phase-425 W3b — record a reserved parameter's effect. Today that is
    /// `use_sim_time` and nothing else: it is the tree's only reserved name,
    /// and [`time_source::USE_SIM_TIME_PARAM`](crate::time_source::USE_SIM_TIME_PARAM)
    /// is the only such constant.
    ///
    /// Called only after the store ACCEPTED a declaration, and it reads the
    /// value back OUT of the store instead of taking the caller's: what the
    /// switch must follow is what the store holds, and the two are the same
    /// thing only while every write succeeds (issue 1202). The read is
    /// [`refresh_use_sim_time_from_store`](Self::refresh_use_sim_time_from_store),
    /// the same one the runtime `ros2 param set` path uses, so the declare path
    /// and the wire path cannot disagree about the value.
    ///
    /// A non-bool `use_sim_time` is IGNORED rather than rejected: parameter
    /// declaration has no channel to report a complaint on (it returns "did the
    /// store take it"), and refusing the declaration outright would fail a node
    /// for a parameter ROS 2 lets it declare. The time source simply does not
    /// attach, which is the same outcome as `false`.
    ///
    /// Not covered: [`Executor::parameter`](Self::parameter)'s
    /// [`ParameterBuilder`](nros_params::ParameterBuilder) borrows the server
    /// and declares through it, so the executor never sees the write and
    /// `use_sim_time` named that way attaches nothing — issue 1203.
    /// Issue 1203 — finish a `use_sim_time` that went through
    /// [`parameter`](Self::parameter)'s builder.
    ///
    /// The builder held the store while it declared, so nothing told the
    /// executor; this is the spin after, reading the store back. A builder that
    /// declared the name gets the reserved-parameter hook a `declare_parameter`
    /// would have run. One that was dropped without declaring leaves the node
    /// with no `use_sim_time`, because `parameter_on` stepped the placeholder
    /// aside for it, so the placeholder goes back.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    fn settle_builder_reserved_parameters(&mut self) {
        let Some(params) = self.params.as_deref_mut() else {
            return;
        };
        if !params.sim_time_via_builder.contains(&true) {
            return;
        }
        let pending = core::mem::replace(
            &mut params.sim_time_via_builder,
            [false; crate::param_sizing::MAX_SERVICE_SETS],
        );
        let mut declared = false;
        for (index, _) in pending.iter().enumerate().filter(|(_, p)| **p) {
            let node = super::node_record::NodeId(index as u8);
            let present = self.params.as_deref().is_some_and(|p| {
                p.server
                    .get(node.into(), crate::time_source::USE_SIM_TIME_PARAM)
                    .is_some()
            });
            if present {
                declared = true;
            } else {
                self.seed_use_sim_time_default(node);
            }
        }
        if declared {
            self.note_reserved_parameter(crate::time_source::USE_SIM_TIME_PARAM);
        }
    }

    fn note_reserved_parameter(&mut self, name: &str) {
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if name == crate::time_source::USE_SIM_TIME_PARAM {
            self.refresh_use_sim_time_from_store();
        }
        let _ = name;
    }

    /// phase-425 W3b — a parameter service handled `n` requests this spin.
    ///
    /// The hook exists so `use_sim_time` can be re-read after a runtime
    /// `ros2 param set`, WITHOUT a per-spin scan of the store. It takes the
    /// count unconditionally and ignores it when `sim-time` is off, rather than
    /// the call sites carrying the feature test: `handled` was then assigned and
    /// never read in the `param-services`-without-`sim-time` combo, which is a
    /// `-D warnings` error `check-build` catches and the narrower per-crate
    /// clippy runs do not.
    #[inline]
    fn note_param_services_ran(&mut self, handled: usize) {
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if handled > 0 {
            self.refresh_use_sim_time_from_store();
        }
        let _ = handled;
        self.report_truncated_descriptions();
        #[cfg(feature = "param-services")]
        self.flush_parameter_events();
    }

    /// phase-446 F2 -- log each parameter whose description did not fit
    /// `NROS_PARAMS_MAX_DESCRIPTION_BYTES`, once, naming the knob.
    ///
    /// `nros-params` has no logger, so it truncates, records the truncation on
    /// the stored descriptor, and hands it over here. Asked on every spin
    /// because a declaration can arrive through builders this executor never
    /// sees the end of (`parameter::<T>()` returns the store's own builder);
    /// while nothing is pending the store answers from one flag, without
    /// walking its table.
    #[cold]
    fn report_truncated_descriptions(&mut self) {
        let Some(params) = self.params.as_deref_mut() else {
            return;
        };
        let nodes = &self.nodes;
        params
            .server
            .take_truncated_descriptions(|key, name, text| {
                let (ns, node) = nodes
                    .get(key.index())
                    .map_or(("", "?"), |r| (r.namespace.as_str(), r.name.as_str()));
                // phase-446 F2; issue 2686 -- name the field that was cut and the
                // knob that sizes IT: a constraints text has its own.
                nros_log::log_warn!(
                    nros_log::get_logger("nros"),
                    "parameter `{}` on node {}/{}: its {} is longer than \
                 {} ({} bytes), so `ros2 param describe` answers it truncated \
                 at a character boundary. Raise {} to keep it whole; 0 stores \
                 none. Logged once for this parameter.",
                    name,
                    ns.trim_end_matches('/'),
                    node,
                    text.field(),
                    text.knob(),
                    text.capacity(),
                    text.knob()
                );
            });
    }

    /// Declare a parameter with a value and descriptor on the PRIMARY node.
    /// Returns `true` if successful.
    ///
    /// The sibling of [`Self::declare_parameter`],
    /// with the identical `else { false }` arm and no attribute. W6 marked the
    /// one method its audit named; this is the site three lines below it, which
    /// is the shape CLAUDE.md's "fix the CLASS, not the reported site" rule
    /// exists for.
    #[must_use]
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.declare_parameter_with_descriptor(..)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn declare_parameter_with_descriptor(
        &mut self,
        name: &str,
        value: nros_params::ParameterValue,
        descriptor: nros_params::ParameterDescriptor,
    ) -> bool {
        let node = super::node_record::NodeId::PRIMARY;
        self.observe_code_parameter_declare(node, name, Some(&value), value.param_type());
        self.declare_parameter_with_descriptor_on(node, name, value, descriptor)
    }

    /// Declare a parameter with a value and descriptor on a named node.
    pub(crate) fn declare_parameter_with_descriptor_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: nros_params::ParameterValue,
        descriptor: nros_params::ParameterDescriptor,
    ) -> bool {
        self.ensure_parameter_store();
        // phase-430 W2 — same rule as the sibling above: the app's own
        // declaration, descriptor and all, replaces the auto-declared default.
        let yielded = self.yield_seeded_use_sim_time(node, name);
        // Issue 2070 — borrowed, as on the sibling path; the override branch
        // has its own frame.
        let accepted = if self.has_argv_param_override(node, name) {
            self.declare_described_overridden(node, name, &value, descriptor)
        } else {
            match &mut self.params {
                Some(params) => params
                    .server
                    .try_declare_ref(node.into(), name, &value, Some(descriptor))
                    .is_ok(),
                None => false,
            }
        };
        if yielded && !accepted {
            self.seed_use_sim_time_default(node);
        }
        // phase-430 W3 / issue 1202 — the sibling declare path, which had NO
        // reserved hook at all: `declare_parameter_with_descriptor` stored
        // `use_sim_time` and attached nothing, so the same declaration meant
        // two different things depending on whether the app passed a
        // descriptor. Same seam, same verdict ordering, one shared hook.
        if accepted {
            self.note_reserved_parameter(name);
        }
        accepted
    }

    /// Issue 2070 — the override branch of
    /// [`declare_parameter_with_descriptor_on`](Self::declare_parameter_with_descriptor_on),
    /// in its own frame.
    ///
    /// phase-482 W5 — an argv override that the DESCRIPTOR refuses (out of
    /// range, or read-only with a different value) must not cost the
    /// parameter its existence: log it, then declare the code's default.
    #[inline(never)]
    fn declare_described_overridden(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        declared: &nros_params::ParameterValue,
        descriptor: nros_params::ParameterDescriptor,
    ) -> bool {
        // Issue 2118 -- the frame's one value, filled in place.
        let mut value = nros_params::ParameterValue::NotSet;
        let overridden = self.argv_param_override(node, name, declared, &mut value);
        let Some(params) = &mut self.params else {
            return false;
        };
        if params
            .server
            .try_declare_ref(
                node.into(),
                name,
                if overridden { &value } else { declared },
                Some(descriptor.clone()),
            )
            .is_ok()
        {
            return true;
        }
        if !overridden {
            return false;
        }
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "parameter override for `{}` was refused by its descriptor; the declared \
             default stands",
            name
        );
        params
            .server
            .try_declare_ref(node.into(), name, declared, Some(descriptor))
            .is_ok()
    }

    /// THE writer.
    ///
    /// Set an ALREADY-DECLARED parameter on the executor's primary node, with
    /// the same rules a remote `ros2 param set` gets: read-only, type, range
    /// (min/max/step), and the refusal of a name the node never
    /// declared unless that node opted in through
    /// [`allow_undeclared_parameters_on`](Self::allow_undeclared_parameters_on).
    ///
    /// It routes through [`ParameterServer::apply`](nros_params::ParameterServerOps::apply),
    /// which is what makes the C and C++ facades, the by-value oracle, the
    /// streaming service path and the atomic pre-check agree — a facade that
    /// wrote the slot directly would be a second answer to "may this set
    /// happen", which is the class the C API's thin-wrapper discipline forbids. An in-image caller
    /// that genuinely wants declare-on-write names
    /// `params_mut()`/`set_or_declare` and has opted in by naming it.
    ///
    /// Returns `Err(ParameterError::NotFound)` when the store does not exist
    /// yet (no parameter has been declared and no services registered).
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.set_parameter(name, value)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn set_parameter(
        &mut self,
        name: &str,
        value: nros_params::ParameterValue,
    ) -> Result<(), nros_params::ParameterError> {
        self.set_parameter_on(super::node_record::NodeId::PRIMARY, name, value)
    }

    /// [`set_parameter`](Self::set_parameter) on a named node.
    pub(crate) fn set_parameter_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: nros_params::ParameterValue,
    ) -> Result<(), nros_params::ParameterError> {
        self.set_parameter_on_ref(node, name, &value)
    }

    /// [`set_parameter_on`](Self::set_parameter_on), borrowing the value --
    /// issue 2104, and the one the by-value spelling forwards to. The value is
    /// copied once, into its slot (`ParameterServer::apply_ref`).
    pub(crate) fn set_parameter_on_ref(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: &nros_params::ParameterValue,
    ) -> Result<(), nros_params::ParameterError> {
        // Reserved parameters (`use_sim_time`) take effect on a set exactly as
        // they do on a declare — this is the seam every language funnels
        // through, so hooking it once here covers all of them.
        //
        // AFTER the store's verdict and only on `Success`, for the reason issue
        // 1202 gives one function up: the hook used to run first and off the
        // caller's value, so a write the store REFUSED still moved the switch
        // and left sim time recorded as on with no source attached. `apply` has
        // more ways to refuse than `declare` does — read-only, type, range,
        // undeclared-without-the-node-option — so a writer that hooked first
        // would reach that state from four directions instead of one.
        let result = match &mut self.params {
            Some(params) => params.server.apply_ref(node.into(), name, value),
            None => Err(nros_params::ParameterError::NotFound),
        };
        if result.is_ok() {
            self.note_reserved_parameter(name);
        }
        result
    }

    /// phase-491 W2 (RFC-0105 D7) — rclc's LOCAL typed set on `node`:
    /// type, the on-set hooks with `(old, new)`, the write. Read-only and
    /// range are NOT checked, because rclc's owner of a parameter is not bound
    /// by them; remote writes keep [`set_parameter_on`](Self::set_parameter_on)'s
    /// rules. The reserved-parameter hook runs on success, as on every writer.
    pub(crate) fn set_parameter_local_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        value: nros_params::ParameterValue,
    ) -> Result<(), nros_params::ParameterError> {
        let result = match &mut self.params {
            Some(params) => params.server.set_local(node.into(), name, value),
            None => Err(nros_params::ParameterError::NotFound),
        };
        if result.is_ok() {
            self.note_reserved_parameter(name);
        }
        result
    }

    #[cfg(feature = "param-services")]
    /// Issue 2023 — the serving half of `/parameter_events`: a node whose six
    /// services just came up publishes its events unless it opted out. A
    /// failure is LOGGED and the services stay up: `ros2 param` still works,
    /// and a publisher slot the image did not size for is a fact to report,
    /// not a reason to take the services down with it.
    #[inline(never)]
    fn start_parameter_events_for_served_node(&mut self, node: super::node_record::NodeId) {
        if self
            .params
            .as_deref()
            .is_some_and(|p| p.events_opt_out.get(node.into()))
        {
            return;
        }
        if let Err(e) = self.enable_parameter_events_on(node) {
            report_parameter_events_refused(e);
        }
    }

    #[cfg(feature = "param-services")]
    /// Issue 2023 — `node` publishes no `/parameter_events` (rclc's
    /// `notify_changed_over_dds = false`; rclcpp's
    /// `start_parameter_event_publisher(false)`). Stops logging its changes,
    /// keeps [`register_parameter_services`](Self::register_parameter_services)
    /// from switching them on, and drops the node's publisher (issue 2493),
    /// so the graph no longer lists it as one. Other nodes' publishers stay.
    pub(crate) fn disable_parameter_events_on(&mut self, node: super::node_record::NodeId) {
        if !self.ensure_parameter_store() {
            return;
        }
        if let Some(params) = self.params.as_deref_mut() {
            params.events_opt_out.set(node.into(), true);
            params.server.set_parameter_events(node.into(), false);
            params.event_publishers.retain(|e| e.node != node.index());
        }
    }

    // Gated like its only callers, the `tests` module (`executor/mod.rs`).
    #[cfg(all(
        test,
        feature = "param-services",
        feature = "alloc",
        not(feature = "rmw-cffi")
    ))]
    /// Issue 2493 — `node`'s `/parameter_events` publisher, if it has one.
    pub(crate) fn parameter_event_publisher(
        &self,
        node: super::node_record::NodeId,
    ) -> Option<&session::RmwPublisher> {
        self.params.as_deref().and_then(|p| {
            p.event_publishers
                .iter()
                .find(|e| e.node == node.index())
                .map(|e| &e.publisher)
        })
    }

    #[cfg(feature = "param-services")]
    /// phase-491 W3 (RFC-0105 D8) — publish `node`'s parameter changes on
    /// `/parameter_events` (rclc's `notify_changed_over_dds`).
    ///
    /// Creates the node's own `/parameter_events` publisher on the first
    /// call (see `ParamState::event_publishers`; one per node since issue
    /// 2493, as stock), typed
    /// `rcl_interfaces/msg/ParameterEvent`, RELIABLE + VOLATILE as upstream's
    /// `parameter_events` profile. Its depth is upstream's 1000 on a hosted
    /// build and `NROS_PARAMS_EVENTS_DEPTH` (default 1) otherwise, because a
    /// reliable DDS writer's history is memory the RMW reserves; depth is not
    /// a matching criterion, so an upstream subscriber still matches.
    /// Idempotent.
    pub(crate) fn enable_parameter_events_on(
        &mut self,
        node: super::node_record::NodeId,
    ) -> Result<(), NodeError> {
        type Event = nros_rcl_interfaces::msg::ParameterEvent;
        if !self.ensure_parameter_store() {
            return Err(NodeError::Transport(TransportError::BadAlloc));
        }
        let idx = node.index();
        if idx >= crate::param_sizing::MAX_SERVICE_SETS {
            return Err(NodeError::NodeTableFull);
        }
        // Issue 2023 — an explicit request overrides an earlier opt-out.
        if let Some(params) = self.params.as_deref_mut() {
            params.events_opt_out.set(node.into(), false);
        }
        if self
            .params
            .as_ref()
            .is_some_and(|p| p.event_publishers.iter().any(|e| e.node == idx))
        {
            if let Some(params) = self.params.as_mut() {
                params.server.set_parameter_events(node.into(), true);
            }
            return Ok(());
        }
        // The event is encoded into the services' reply buffer; on the heap
        // road that pair is allocated with the first service set, which may
        // not exist yet.
        #[cfg(feature = "alloc")]
        if let Some(params) = self.params.as_mut()
            && params.buffers.is_none()
        {
            params.buffers = Some(
                crate::parameter_services::ParamServiceBuffers::try_with_capacity(
                    crate::parameter_services::param_service_buffer_bytes(),
                )
                .ok_or(NodeError::Transport(TransportError::BadAlloc))?,
            );
        }
        crate::rmw_type_registry::register_type::<Event>()?;
        let qos = QoSProfile::parameter_events_default().depth(nros_params::PARAM_EVENTS_DEPTH);
        // Issue 2493 — one slot per parameter node; refused, not created,
        // when every slot is taken.
        if self
            .params
            .as_ref()
            .is_some_and(|p| p.event_publishers.is_full())
        {
            return Err(NodeError::NodeTableFull);
        }
        let handle = create_param_event_pub(self, node, qos)?;
        if let Some(params) = self.params.as_mut() {
            let _ = params
                .event_publishers
                .push(crate::param_store::EventPublisher {
                    node: idx,
                    publisher: handle,
                });
            params.server.set_parameter_events(node.into(), true);
        }
        Ok(())
    }

    #[cfg(feature = "param-services")]
    /// Publish every pending parameter change, one
    /// `ParameterEvent` each, oldest first. Runs after each spin's parameter
    /// services and after every C or C++ parameter call; nothing allocates.
    pub fn flush_parameter_events(&mut self) {
        let stamp_ns = self
            .epoch_us_fn
            .or(self.clock_us_fn)
            .map_or(0, |clock| clock().saturating_mul(1000));
        let mut lost = ParameterEventsLost::default();
        loop {
            let Some(params) = self.params.as_mut() else {
                return;
            };
            // Issue 2023 — a node's start-up event first, then the log.
            let Some(event) = params
                .server
                .pop_initial_parameter_event()
                .or_else(|| params.server.pop_parameter_event())
            else {
                break;
            };
            let idx = event.node.index();
            // Issue 2956 -- the session the event's publisher is on: its
            // node's, or the primary for the executor-identity publisher
            // (`create_param_event_pub`).
            let session_idx = self.nodes.get(idx).map_or(0, |r| r.session_idx);
            // The capacity the reply buffer prices an event's name at.
            let mut fqn = heapless::String::<{ crate::param_sizing::EVENT_NODE_NAME_CAP }>::new();
            match self.nodes.get(idx) {
                Some(r) => {
                    if let Ok(f) = crate::names::fully_qualified_name(&r.name, &r.namespace) {
                        let _ = fqn.push_str(f.as_str());
                    }
                }
                None => {
                    if let Ok(f) =
                        crate::names::fully_qualified_name(&self.node_name, &self.namespace)
                    {
                        let _ = fqn.push_str(f.as_str());
                    }
                }
            }
            let Some(params) = self.params.as_mut() else {
                return;
            };
            let crate::param_store::ParamState {
                server,
                buffers,
                event_publishers,
                ..
            } = &mut **params;
            // Issue 2493 — the event goes out on its OWN node's publisher.
            let (Some(publisher), Some(buffers)) = (
                event_publishers
                    .iter()
                    .find(|e| e.node == idx)
                    .map(|e| &e.publisher),
                buffers.as_mut(),
            ) else {
                continue;
            };
            let value = match event.kind {
                nros_params::ParameterEventKind::Deleted => None,
                _ => server.get(event.node, event.name.as_str()),
            };
            let encoded = crate::parameter_services::encode_parameter_event(
                buffers.reply_mut(),
                stamp_ns,
                fqn.as_str(),
                event.kind,
                event.name.as_str(),
                value,
            );
            match encoded {
                Some(n) => {
                    // Issue 2956 -- the writer is on-demand.
                    let session = if session_idx == 0 {
                        Some(&*self.session)
                    } else {
                        self.extra_sessions.get((session_idx - 1) as usize)
                    };
                    let sent = session.is_some_and(|s| {
                        session::publish_on_demand::<nros_rcl_interfaces::msg::ParameterEvent>(
                            s,
                            publisher,
                            self.domain_id,
                            &buffers.reply_mut()[..n],
                        )
                        .is_ok()
                    });
                    if !sent {
                        lost.publish_failed = lost.publish_failed.saturating_add(1);
                    }
                }
                None => {
                    lost.too_big = lost.too_big.saturating_add(1);
                }
            }
        }
        lost.log_full = self
            .params
            .as_mut()
            .map_or(0, |p| p.server.take_parameter_events_dropped());
        if lost.any() {
            Self::report_parameter_events_lost(&lost);
        }
    }

    #[cfg(feature = "param-services")]
    #[cold]
    fn report_parameter_events_lost(lost: &ParameterEventsLost) {
        // Issue 2023 — an event that does not fit is REFUSED whole, never
        // truncated into a malformed sample; these lines are how anyone hears.
        // Issue 3041 — one line per cause, each naming its own remedy: a
        // single line for all three named none.
        let logger = nros_log::get_logger("nros");
        if lost.log_full > 0 {
            nros_log::log_error!(
                logger,
                "{} /parameter_events message(s) were not published: the parameter change log \
                 (PARAMETER_EVENT_LOG_LEN) filled between two flushes. The parameters themselves \
                 changed.",
                lost.log_full
            );
        }
        if lost.too_big > 0 {
            nros_log::log_error!(
                logger,
                "{} /parameter_events message(s) were not published: the event did not fit the \
                 parameter-service reply buffer (NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES) and was \
                 refused rather than truncated. The parameters themselves changed.",
                lost.too_big
            );
        }
        if lost.publish_failed > 0 {
            nros_log::log_error!(
                logger,
                "{} /parameter_events message(s) were not published: the publish failed. The \
                 parameters themselves changed.",
                lost.publish_failed
            );
        }
    }

    /// phase-491 W2 — a remote `NOT_SET` on `node` deletes the parameter
    /// (rclc) instead of being refused (rclcpp). See
    /// [`ParameterServer::set_delete_on_not_set`](nros_params::ParameterServerOps::set_delete_on_not_set).
    pub(crate) fn delete_parameters_on_not_set_on(
        &mut self,
        node: super::node_record::NodeId,
        on: bool,
    ) {
        self.ensure_parameter_store();
        if let Some(params) = &mut self.params {
            params.server.set_delete_on_not_set(node.into(), on);
        }
    }

    /// May a remote set DECLARE a name this node never declared? Upstream's
    /// `allow_undeclared_parameters` node option (issue 1151), per node since
    /// phase-426 W1: switching it on for one node leaves its siblings
    /// refusing.
    pub(crate) fn allow_undeclared_parameters_on(
        &mut self,
        node: super::node_record::NodeId,
        allow: bool,
    ) {
        if allow {
            self.observe_undeclared_parameters(node);
        }
        self.ensure_parameter_store();
        if let Some(params) = &mut self.params {
            params.server.set_allow_undeclared(node.into(), allow);
        }
    }

    /// [`allow_undeclared_parameters_on`](Self::allow_undeclared_parameters_on)
    /// for the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.allow_undeclared_parameters(allow)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn allow_undeclared_parameters(&mut self, allow: bool) {
        self.allow_undeclared_parameters_on(super::node_record::NodeId::PRIMARY, allow);
    }

    /// Get a parameter value by name from the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.get_parameter(name)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn get_parameter(&self, name: &str) -> Option<&nros_params::ParameterValue> {
        self.get_parameter_on(super::node_record::NodeId::PRIMARY, name)
    }

    // Issue 3020.
    /// Whether `node`'s code declared `name`; a launch seed it has not
    /// declared yet does not count (rclcpp's `has_parameter`). See
    /// `ParameterServer::is_declared`.
    pub(crate) fn has_declared_parameter_on(
        &self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> bool {
        self.params
            .as_deref()
            .is_some_and(|p| p.server.is_declared(node.into(), name))
    }

    /// Get a parameter value by name from a named node.
    pub(crate) fn get_parameter_on(
        &self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> Option<&nros_params::ParameterValue> {
        self.params.as_deref()?.server.get(node.into(), name)
    }

    /// Get an integer parameter value by name from the primary node (convenience).
    pub fn get_parameter_integer(&self, name: &str) -> Option<i64> {
        self.params
            .as_ref()?
            .server
            .get_integer(super::node_record::NodeId::PRIMARY.into(), name)
    }

    /// Get a reference to the parameter server (if registered).
    pub fn params(&self) -> Option<&nros_params::ParameterServer<'s>> {
        self.params.as_deref().map(|p| &p.server)
    }

    /// Get a mutable reference to the parameter server (if registered).
    pub fn params_mut(&mut self) -> Option<&mut nros_params::ParameterServer<'s>> {
        self.params.as_deref_mut().map(|p| &mut p.server)
    }

    /// Create a typed parameter builder (rclrs-compatible API).
    ///
    /// Returns a [`ParameterBuilder`] for fluent parameter declaration with
    /// `.default()`, `.description()`, `.range()`, and terminal methods
    /// `.mandatory()`, `.optional()`, or `.read_only()`.
    ///
    /// Returns [`NodeError::NotInitialized`] if parameter services have
    /// not been registered yet — call [`register_parameter_services`]
    /// first.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let max_speed = executor.parameter::<f64>("max_speed")?
    ///     .default(25.0)
    ///     .description("Maximum velocity (m/s)")
    ///     .read_only()?;
    /// ```
    ///
    /// [`ParameterBuilder`]: nros_params::ParameterBuilder
    /// [`register_parameter_services`]: Self::register_parameter_services
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.declare_parameter::<T>(name)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn parameter<'a, T: nros_params::ParameterVariant>(
        &'a mut self,
        name: &'a str,
    ) -> Result<nros_params::ParameterBuilder<'a, 's, T>, NodeError> {
        self.parameter_on(super::node_record::NodeId::PRIMARY, name)
    }

    /// [`parameter`](Self::parameter) on a named node.
    pub(crate) fn parameter_on<'a, T: nros_params::ParameterVariant>(
        &'a mut self,
        node: super::node_record::NodeId,
        name: &'a str,
    ) -> Result<nros_params::ParameterBuilder<'a, 's, T>, NodeError> {
        // Issue 2670 -- observed here, where the typed builder starts, because
        // its terminals live in nros-params and know no node name. Reached only
        // by `parameter` and `Node::declare_parameter`; no C, C++ or
        // declarative route builds a typed builder.
        self.observe_code_parameter_declare(node, name, None, T::parameter_type());
        // phase-515 R10 — the store comes into being on first use, as it
        // does for `declare_parameter_on`: `Node::declare_parameter` is the
        // user-facing declaration now, and it must not need a call the old
        // one did not. `NotInitialized` remains for a heap that refused it.
        self.ensure_parameter_store();
        // Issue 1203 — a reserved name the executor acts on. The builder
        // declares through its own borrow of the store, so the seeded
        // placeholder has to leave first (or the declaration is refused, the
        // way a second `declare_parameter` is), and the next spin reads back
        // what was declared.
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if name == crate::time_source::USE_SIM_TIME_PARAM {
            self.yield_seeded_use_sim_time(node, name);
            if let Some(pending) = self
                .params
                .as_deref_mut()
                .and_then(|p| p.sim_time_via_builder.get_mut(node.index()))
            {
                *pending = true;
            }
        }
        let server = self
            .params
            .as_mut()
            .map(|p| &mut p.server)
            .ok_or(NodeError::NotInitialized)?;
        Ok(nros_params::ParameterBuilder::new(
            server,
            node.into(),
            name,
        ))
    }

    // ========================================================================
    // phase-417 W4.a — the surface C and C++ forward to
    //
    // Every one of these is a forwarder onto `nros_params::ParameterServer`,
    // the ONE store. They exist on the executor because that is the object the
    // FFI holds: a C caller has an `rclc_executor_t*` and an `rcl_node_t*`,
    // and a C++ node has its `node_id`. Nothing here keeps state — a wrapper
    // that did would be the second store phase-426 removed.
    // ========================================================================

    /// Attach a description and free-text constraints to a declared parameter
    /// on `node` — rclc's `rclc_add_parameter_description`.
    pub(crate) fn set_parameter_description_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        description: &str,
        additional_constraints: &str,
    ) -> bool {
        match &mut self.params {
            Some(params) => params.server.set_parameter_description(
                node.into(),
                name,
                description,
                additional_constraints,
            ),
            None => false,
        }
    }

    /// [`set_parameter_description_on`](Self::set_parameter_description_on) for
    /// the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.set_parameter_description(..)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn set_parameter_description(
        &mut self,
        name: &str,
        description: &str,
        additional_constraints: &str,
    ) -> bool {
        self.set_parameter_description_on(
            super::node_record::NodeId::PRIMARY,
            name,
            description,
            additional_constraints,
        )
    }

    /// Mark a declared parameter read-only — rclc's
    /// `rclc_set_parameter_read_only`. Every later write, local or remote, is
    /// refused.
    pub(crate) fn set_parameter_read_only_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        read_only: bool,
    ) -> bool {
        match &mut self.params {
            Some(params) => params
                .server
                .set_parameter_read_only(node.into(), name, read_only),
            None => false,
        }
    }

    /// [`set_parameter_read_only_on`](Self::set_parameter_read_only_on) for the
    /// primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.set_parameter_read_only(..)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn set_parameter_read_only(&mut self, name: &str, read_only: bool) -> bool {
        self.set_parameter_read_only_on(super::node_record::NodeId::PRIMARY, name, read_only)
    }

    /// Attach an integer range — rclc's
    /// `rclc_add_parameter_constraint_integer`. Refuses an ill-formed range or
    /// one the current value does not satisfy.
    pub(crate) fn set_parameter_integer_range_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        min: i64,
        max: i64,
        step: i64,
    ) -> bool {
        match &mut self.params {
            Some(params) => {
                params
                    .server
                    .set_parameter_integer_range(node.into(), name, min, max, step)
            }
            None => false,
        }
    }

    /// [`set_parameter_integer_range_on`](Self::set_parameter_integer_range_on)
    /// for the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.set_parameter_integer_range(..)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn set_parameter_integer_range(
        &mut self,
        name: &str,
        min: i64,
        max: i64,
        step: i64,
    ) -> bool {
        self.set_parameter_integer_range_on(
            super::node_record::NodeId::PRIMARY,
            name,
            min,
            max,
            step,
        )
    }

    /// Attach a floating-point range — rclc's
    /// `rclc_add_parameter_constraint_double`.
    pub(crate) fn set_parameter_float_range_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
        min: f64,
        max: f64,
        step: f64,
    ) -> bool {
        match &mut self.params {
            Some(params) => {
                params
                    .server
                    .set_parameter_float_range(node.into(), name, min, max, step)
            }
            None => false,
        }
    }

    /// [`set_parameter_float_range_on`](Self::set_parameter_float_range_on) for
    /// the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.set_parameter_float_range(..)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn set_parameter_float_range(&mut self, name: &str, min: f64, max: f64, step: f64) -> bool {
        self.set_parameter_float_range_on(super::node_record::NodeId::PRIMARY, name, min, max, step)
    }

    /// The descriptor of a declared parameter — rclcpp's
    /// `describe_parameter`, rclrs's `ParameterBuilder` readback. `None` when
    /// the parameter is not declared on `node`, or was declared without one.
    pub(crate) fn describe_parameter_on(
        &self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> Option<&nros_params::ParameterDescriptor> {
        self.params
            .as_ref()?
            .server
            .get_descriptor(node.into(), name)
    }

    /// [`describe_parameter_on`](Self::describe_parameter_on) for the primary
    /// node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.describe_parameter(name)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn describe_parameter(&self, name: &str) -> Option<&nros_params::ParameterDescriptor> {
        self.describe_parameter_on(super::node_record::NodeId::PRIMARY, name)
    }

    /// The declared TYPE of a parameter — rclcpp's `get_parameter_types`, and
    /// the local answer to the `~/get_parameter_types` service.
    pub(crate) fn get_parameter_type_on(
        &self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> Option<nros_params::ParameterType> {
        self.params.as_deref()?.server.get_type(node.into(), name)
    }

    /// [`get_parameter_type_on`](Self::get_parameter_type_on) for the primary
    /// node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.get_parameter_type(name)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn get_parameter_type(&self, name: &str) -> Option<nros_params::ParameterType> {
        self.get_parameter_type_on(super::node_record::NodeId::PRIMARY, name)
    }

    /// The names a node has declared, filtered by prefix — rclcpp's
    /// `list_parameters`, and the local answer to `~/list_parameters`. An
    /// empty prefix lists them all.
    pub(crate) fn list_parameters_on<'p>(
        &'p self,
        node: super::node_record::NodeId,
        prefix: &'p str,
    ) -> impl Iterator<Item = &'p str> {
        self.params
            .as_ref()
            .into_iter()
            .flat_map(move |p| p.server.list_with_prefix(node.into(), prefix))
    }

    /// How many parameters `node` holds that someone DECLARED -- every name
    /// [`list_parameters_on`](Self::list_parameters_on) yields, less the
    /// runtime's seeded `use_sim_time` placeholder while it is still one.
    ///
    /// This is the count an rclc parameter server's `max_params` is measured
    /// against. rclc never declares `use_sim_time`, so an application sizes
    /// `max_params` for its own names; charging it for a placeholder the
    /// runtime seeded (and steps aside the moment the application declares
    /// the name itself) made a node sized exactly for its parameters refuse
    /// its last one once the stock interface set carried `sim_time`.
    pub(crate) fn declared_parameter_count_on(&self, node: super::node_record::NodeId) -> usize {
        let listed = self.list_parameters_on(node, "").count();
        listed.saturating_sub(usize::from(self.sim_time_placeholder_on(node)))
    }

    /// Whether `node`'s `use_sim_time` is still the runtime's placeholder.
    fn sim_time_placeholder_on(&self, node: super::node_record::NodeId) -> bool {
        #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
        if let Some(params) = self.params.as_deref()
            && params.sim_time_seeded.get(node.index()).copied() == Some(true)
        {
            return true;
        }
        let _ = node;
        false
    }

    /// [`list_parameters_on`](Self::list_parameters_on) for the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.list_parameters(prefix)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn list_parameters<'p>(&'p self, prefix: &'p str) -> impl Iterator<Item = &'p str> {
        self.list_parameters_on(super::node_record::NodeId::PRIMARY, prefix)
    }

    /// All-or-nothing multi-set on `node` — rclcpp's
    /// `set_parameters_atomically`.
    ///
    /// We SERVED `~/set_parameters_atomically` and offered it in no language,
    /// so the only way to reach our own atomic set was over the wire. This is
    /// the same call the service handler makes.
    ///
    /// `items` yields `None` for an element that could not be turned into a
    /// value at all; that refuses the batch like any failing check.
    pub(crate) fn set_parameters_atomically_on<'x, I>(
        &mut self,
        node: super::node_record::NodeId,
        items: I,
    ) -> Result<(), nros_params::ParameterError>
    where
        I: Iterator<Item = Option<(&'x str, nros_params::ParameterValue)>> + Clone,
    {
        match &mut self.params {
            Some(params) => params.server.apply_atomically(node.into(), items),
            None => Err(nros_params::ParameterError::NotFound),
        }
    }

    /// [`set_parameters_atomically_on`](Self::set_parameters_atomically_on),
    /// with element `i` FILLED into one scratch value by `fill(i, slot)`
    /// (`ParameterServer::apply_atomically_with`, issue 2104). For a caller
    /// that would otherwise build each ~8 KiB value on its own stack.
    pub(crate) fn set_parameters_atomically_with_on<'x>(
        &mut self,
        node: super::node_record::NodeId,
        count: usize,
        fill: impl FnMut(usize, &mut nros_params::ParameterValue) -> Option<&'x str>,
    ) -> Result<(), nros_params::ParameterError> {
        match &mut self.params {
            Some(params) => params
                .server
                .apply_atomically_with(node.into(), count, fill),
            None => Err(nros_params::ParameterError::NotFound),
        }
    }

    /// [`set_parameters_atomically_on`](Self::set_parameters_atomically_on) for
    /// the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.set_parameters_atomically(items)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn set_parameters_atomically<'x, I>(
        &mut self,
        items: I,
    ) -> Result<(), nros_params::ParameterError>
    where
        I: Iterator<Item = Option<(&'x str, nros_params::ParameterValue)>> + Clone,
    {
        self.set_parameters_atomically_on(super::node_record::NodeId::PRIMARY, items)
    }

    /// Undeclare a parameter — rclcpp's `undeclare_parameter`, rclc's
    /// `rclc_delete_parameter`. The slot is freed for a later declaration.
    pub(crate) fn undeclare_parameter_on(
        &mut self,
        node: super::node_record::NodeId,
        name: &str,
    ) -> bool {
        match &mut self.params {
            Some(params) => params.server.remove(node.into(), name),
            None => false,
        }
    }

    /// [`undeclare_parameter_on`](Self::undeclare_parameter_on) for the primary
    /// node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.undeclare_parameter(name)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn undeclare_parameter(&mut self, name: &str) -> bool {
        self.undeclare_parameter_on(super::node_record::NodeId::PRIMARY, name)
    }

    /// Register an accept/reject hook for writes to `node` — rclcpp's
    /// `add_on_set_parameters_callback`.
    ///
    /// It runs on every write that reaches the store through
    /// [`set_parameter_on`](Self::set_parameter_on), which is the seam the six
    /// `rcl_interfaces/srv/*` servers and both wrapper languages share, so ONE
    /// registration covers a remote `ros2 param set` and a local one alike.
    ///
    /// `None` when all [`nros_params::MAX_ON_SET_CALLBACKS`] slots are taken.
    pub(crate) fn add_on_set_parameters_callback_on(
        &mut self,
        node: super::node_record::NodeId,
        callback: nros_params::OnSetParameterFn,
        ctx: nros_params::OnSetContext,
    ) -> Option<nros_params::OnSetParameterHandle> {
        self.ensure_parameter_store();
        self.params
            .as_mut()?
            .server
            .add_on_set_parameters_callback(node.into(), callback, ctx)
    }

    /// [`add_on_set_parameters_callback_on`](Self::add_on_set_parameters_callback_on)
    /// for the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.add_on_set_parameters_callback(..)` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn add_on_set_parameters_callback(
        &mut self,
        callback: nros_params::OnSetParameterFn,
        ctx: nros_params::OnSetContext,
    ) -> Option<nros_params::OnSetParameterHandle> {
        self.add_on_set_parameters_callback_on(super::node_record::NodeId::PRIMARY, callback, ctx)
    }

    /// Unregister a hook — rclcpp's `remove_on_set_parameters_callback`.
    pub fn remove_on_set_parameters_callback(
        &mut self,
        handle: nros_params::OnSetParameterHandle,
    ) -> bool {
        match &mut self.params {
            Some(params) => params.server.remove_on_set_parameters_callback(handle),
            None => false,
        }
    }

    /// rclrs's `Node::use_undeclared_parameters` — a handle that reads and
    /// writes parameters this node never declared.
    ///
    /// The handle writes through `set_or_declare`, not through the wire-facing
    /// `apply`: `allow_undeclared_parameters` governs what a REMOTE set may
    /// create, and a caller who reached for this type has opted in by naming
    /// it. That is rclrs's split too.
    pub(crate) fn use_undeclared_parameters_on(
        &mut self,
        node: super::node_record::NodeId,
    ) -> Result<nros_params::Parameters<'_, 's>, NodeError> {
        self.observe_undeclared_parameters(node);
        self.ensure_parameter_store(); // phase-515 R10, as `parameter_on`
        let server = self
            .params
            .as_mut()
            .map(|p| &mut p.server)
            .ok_or(NodeError::NotInitialized)?;
        Ok(nros_params::Parameters::new(server, node.into()))
    }

    /// [`use_undeclared_parameters_on`](Self::use_undeclared_parameters_on) for
    /// the primary node.
    // phase-515 R10 -- the node is the parameter receiver.
    #[deprecated(
        since = "0.6.0",
        note = "the node is the parameter receiver: call `node.use_undeclared_parameters()` on the `Node` that `create_node` / `node_mut(id)` returns"
    )]
    pub fn use_undeclared_parameters(
        &mut self,
    ) -> Result<nros_params::Parameters<'_, 's>, NodeError> {
        self.use_undeclared_parameters_on(super::node_record::NodeId::PRIMARY)
    }
}

// ============================================================================
// Executor lifecycle — cancel / is_spinning (phase-417 W4.c)
// ============================================================================

// Issue 1177 -- UN-GATED. This block was `#[cfg(feature = "alloc")]` because
// `halt_flag` and `spinning` were `alloc` fields, and neither needed to be: the
// allocator is required to SHARE the halt flag (`halt_flag()` hands out a
// refcounted handle), never to hold it.
//
// Gating it meant a no_std executor could not be stopped, and worse, that
// `nros-c`'s spin loop -- which calls `cancel`, `is_halted`, `is_spinning`,
// `enter_spin_loop` and `exit_spin_loop` with no cfg of its own -- did not
// COMPILE for an embedded image. The safety island found that; no
// merge-gating lane builds this crate without `alloc`.
impl<'s> Executor<'s> {
    /// Request the executor to stop spinning — `rclcpp::Executor::cancel`.
    ///
    /// # ADOPT-BOUNDED
    ///
    /// `cancel` sets a flag the spin loop observes at the NEXT POLL BOUNDARY,
    /// so it returns BEFORE spinning has actually stopped;
    /// [`is_spinning()`](Self::is_spinning) is the observable that tells you
    /// when it has. rclcpp makes the same promise in the same shape, but the
    /// boundary here is one `spin_once` timeout wide (a backend's `drive_io`
    /// blocks up to the poll interval), so "next boundary" is a duration a
    /// caller can measure rather than an implementation detail. The wake flag
    /// below shortens it; it does not remove it.
    ///
    /// Nothing here tears down the session: an executor that has been cancelled
    /// is still initialised, still owns its entities, and can be spun again.
    /// Teardown is a different verb (`fini` / `shutdown`), and collapsing the
    /// two costs a full discovery round on every mode change.
    ///
    /// Safe to call from another thread or a signal handler.
    ///
    /// Also raises the wake flag so a `spin_once` already blocked
    /// inside a backend's `drive_io` falls through to the cancel check on its
    /// next loop iteration instead of waiting out its full `timeout_ms` first.
    pub fn cancel(&self) {
        self.halt_flag
            .store(true, core::sync::atomic::Ordering::SeqCst);
        // The wake flag is the `Arc` half and still needs an allocator. A
        // core-only image simply waits out the poll interval, which is the
        // bounded behaviour the envelope above already promises.
        #[cfg(feature = "alloc")]
        self.wake_flag
            .store(true, core::sync::atomic::Ordering::SeqCst);
        // phase-521 W6 (RFC-0113 D2) — and end a PARK, not only a backend
        // wait. An entry parks until its next deadline rather than for a
        // fixed slice, so a cancel that only raised the flag would wait out
        // that whole park. `nros_platform_wake_signal` is the port's ISR- and
        // signal-safe post, the one an arrival uses.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(wake) = self.node_wake.as_ref() {
            wake.signal();
        }
    }

    /// Wake every worker parked over this
    /// executor: its own and every level's band worker, as an arrival nothing
    /// attributes does. A level parks until its band's next deadline or an
    /// arrival, not for a fixed period, so a runner that stops its levels must
    /// end those parks or wait them out. Lock-free; safe from any thread.
    /// Raises no halt: a woken worker runs one pass and parks again unless its
    /// runner's own stop flag says otherwise.
    pub fn wake_all_workers(&self) {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(ctx) = self.wake_ctx.as_ref() {
            ctx.signal();
        }
    }

    /// Has a [`cancel()`](Self::cancel) been REQUESTED?
    ///
    /// Not the same question as [`is_spinning()`](Self::is_spinning), and both
    /// are kept because both have callers:
    ///
    /// * `is_halted()` — "someone asked this executor to stop." True the instant
    ///   `cancel()` returns, and it stays true until the next spin loop clears
    ///   it on entry. This is the flag a hand-rolled `while !exec.is_halted()`
    ///   loop polls, which is what a BSP that drives `spin_once` itself writes.
    /// * `is_spinning()` — "a spin loop is running right now." Answers the other
    ///   half of the envelope: whether the cancel has been ACTED on yet.
    ///
    /// The two are true together for as long as one poll takes, which is exactly
    /// the window the ADOPT-BOUNDED envelope on `cancel()` describes. Neither is
    /// derivable from the other: an executor that was never spun is neither
    /// halted nor spinning, and one cancelled mid-poll is both.
    ///
    /// The name is the pre-rename spelling and is deliberately NOT deprecated —
    /// `cancel`'s rclcpp pair is a `spinning` observable, not an
    /// `is_cancel_requested` one, so there is no ROS 2 name to adopt here and a
    /// third spelling would buy nothing.
    pub fn is_halted(&self) -> bool {
        self.halt_flag.load(core::sync::atomic::Ordering::SeqCst)
    }

    /// Is a spin loop running on this executor right now?
    ///
    /// rclcpp spells this `Executor::is_spinning()`. True between the entry and
    /// the exit of [`spin`](Self::spin),
    /// [`spin_period`](Self::spin_period), the `open_threaded` worker loop, and
    /// the C / C++ API loops — every construct that owns its own iteration.
    ///
    /// A bare `spin_once` does NOT set it: one poll is not a spin, and a caller
    /// running its own `while` around `spin_once` is the one who knows it is
    /// looping. Such a caller can say so with
    /// [`enter_spin_loop`](crate::executor::ffi::ExecutorFfi::enter_spin_loop).
    ///
    /// See [`is_halted()`](Self::is_halted) for why this is a different question
    /// from "was cancel requested".
    pub fn is_spinning(&self) -> bool {
        self.spinning.load(core::sync::atomic::Ordering::SeqCst)
    }

    /// Declare that the caller is entering a spin loop it drives itself.
    ///
    /// The seam the C and C++ APIs use so their loops answer
    /// [`is_spinning()`](Self::is_spinning) without keeping a flag of their own
    /// (RFC-0019: ergonomics may live in the wrapper, state may not). Also
    /// CLEARS any pending cancel, matching what `spin` does on entry:
    /// a cancel requested before a spin started is not a cancel of THIS spin.
    ///
    /// Pair it with [`exit_spin_loop`](Self::exit_spin_loop) on EVERY exit path,
    /// `break` and early `return` alike — a loop that leaves without it reports
    /// `is_spinning() == true` forever. It is a method pair rather than an RAII
    /// guard on purpose: a guard would have to borrow the executor for the whole
    /// loop, and every caller needs `&mut` inside the body to poll.
    ///
    /// Takes `&self` (the flags are atomics), so the borrow ends at the call.
    pub(crate) fn enter_spin_loop(&self) {
        self.halt_flag
            .store(false, core::sync::atomic::Ordering::SeqCst);
        self.spinning
            .store(true, core::sync::atomic::Ordering::SeqCst);
    }

    /// End the scope opened by [`enter_spin_loop`](Self::enter_spin_loop).
    ///
    /// Idempotent. Leaves the cancel flag alone: "someone asked me to stop" is
    /// the caller's answer to keep or clear, and clearing it here would lose the
    /// reason the loop exited.
    pub(crate) fn exit_spin_loop(&self) {
        self.spinning
            .store(false, core::sync::atomic::Ordering::SeqCst);
    }
}

// ============================================================================
// std-gated spin and halt methods
// ============================================================================

// phase-359 W10 — this impl used to be ONE `#[cfg(feature = "std")]` block.
// Only the wall-clock spin loops in it need `std` (`Instant`, `thread::sleep`,
// `thread::spawn`); `halt` / `is_halted` / `wake` are plain atomic stores on
// flags the struct already owns, and `halt_flag` / `wake_handle` only need
// `Arc`. Gating the BLOCK rather than the items made a no_std image unable to
// stop its own executor — `ExecutorNodeRuntime::spin` carried a matching `std`
// gate for no reason but this one.
// phase-359 W10 — `alloc`, not `std`. The wall-clock spin loops were the
// reason this block was std-gated: `Instant` for the deadline and
// `thread::sleep` for the pacing. Both now go through the platform — the
// executor's own `now_us()` and `nros_platform_sleep_us` — so a no_std
// image can run the same blocking loops a hosted one does instead of
// hand-rolling them in its BSP.
#[cfg(feature = "alloc")]
impl<'s> Executor<'s> {
    /// Blocking spin loop with configurable exit conditions — rclrs's
    /// `Executor::spin(SpinOptions)`.
    ///
    /// ADOPT-BOUNDED. Same name, same argument, same meaning: run
    /// until an exit condition in `opts` says stop. Two bounds, both visible in
    /// the signature:
    ///
    /// * **The error channel is one error, not all of them.** rclrs returns
    ///   `Vec<RclrsError>` and the caller writes `.first_error()?`; there is no
    ///   allocator here, so ours returns `Result<(), NodeError>` carrying the
    ///   FIRST failing callback's error and drops the rest (they are still
    ///   counted in each pass's [`SpinOnceResult`]). Ported line for line, the
    ///   edit is `.first_error()?` -> `?`, which the compiler points at.
    /// * **The loop is a poll loop**, so `opts.poll_interval` is the quantum at
    ///   which every exit condition is observed — a `cancel()` from another
    ///   task, the `timeout` expiring, `max_callbacks` being reached. Requesting
    ///   a `timeout` on a build with no clock is an ERROR, not a silent
    ///   never-ending loop.
    ///
    /// This method was ~~`spin_blocking`~~. `spin` was taken by the
    /// `-> !` task body, which is now [`spin_forever`](Self::spin_forever).
    ///
    /// Runs until one of:
    /// - [`cancel()`](Self::cancel) is called (from
    ///   another thread or signal handler)
    /// - `opts.timeout` expires (if set)
    /// - `opts.max_callbacks` is reached (if set)
    /// - `opts.only_next` is true (single iteration)
    /// - a callback failed and `opts.stop_on_first_error` is set
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Spin until cancelled
    /// executor.spin(SpinOptions::default())?;
    ///
    /// // Spin with 5-second timeout
    /// executor.spin(SpinOptions::new().timeout(core::time::Duration::from_secs(5)))?;
    ///
    /// // Single iteration
    /// executor.spin(SpinOptions::spin_once())?;
    /// ```
    pub fn spin(&mut self, opts: SpinOptions) -> Result<(), NodeError> {
        // phase-427 — was a private ~~`POLL_INTERVAL`~~ const; it is
        // `SpinOptions::poll_interval` now, defaulting to the same 10 ms, so
        // `spin` and `spin_forever` read one value instead of two literals.
        let poll_interval = opts.poll_interval;

        // phase-359 W10 — the executor's own clock. `now_us()` reads the
        // PLATFORM's monotonic counter, and nothing else: the platform API is
        // the clock, so a build with a port has one and a build without has
        // none. There is no `std::time::Instant` third answer any more, which
        // is what used to make "what time is it" depend on whether some crate
        // in the graph happened to name `std`.
        //
        // `None` means this build has NO clock at all — and issue 0709 is what
        // the previous answer here cost. It read: "a timeout cannot be honoured
        // then, and pretending otherwise would exit immediately or never; the
        // honest reading is no deadline". It then picked NEVER. A caller that
        // asked for 50 ms got an infinite loop, silently, in the one API whose
        // whole contract is "returns after N ms" — ten hours of a CI lane
        // before anyone read it as stuck rather than slow.
        //
        // Neither of the two silent readings is honest. An unmet precondition
        // is an ERROR (repo rule, fail-loud): the caller supplied a time
        // quantity this build cannot measure, and only they can decide what to
        // do about it. An UNTIMED `spin` still runs until halt, which
        // is a promise this build can keep.
        let start_us = self.now_us();
        if opts.timeout.is_some() && start_us.is_none() {
            // issue 0709
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "spin: a timeout was requested but this build has no clock \
                 — install one with `ExecutorConfig::clock_us`"
            );
            return Err(NodeError::NotInitialized);
        }
        // `as_micros()` rather than a hand-rolled `ms * 1_000`: the multiply
        // was unchecked, and the unit conversion is `Duration`'s job.
        let timeout_us = opts.timeout.map(|d| d.as_micros() as u64);
        let mut total_callbacks = 0usize;

        // TEMPORARY (phase-554 W3 slice C deletes it) -- a zero-node image's
        // waiting executor-level open, returned rather than counted.
        self.open_pending_on_configured_name()?;
        // The declared endpoint inventory's first-spin check: an `init`
        // endpoint that was never created fails this spin, naming its row.
        self.seal_inventory()?;

        // phase-417 W4.c — clears the cancel flag AND raises `is_spinning`. The
        // clear is the pre-existing behaviour (a cancel requested before this
        // spin is not a cancel of this spin); the raise is what lets a peer
        // thread see that its `cancel()` has not been acted on yet. Every exit
        // below is a `break` to the single tail, which is where the scope ends.
        self.enter_spin_loop();

        loop {
            if self.halt_flag.load(core::sync::atomic::Ordering::SeqCst) {
                break;
            }

            if let (Some(start), Some(limit)) = (start_us, timeout_us)
                && self
                    .now_us()
                    .is_some_and(|now| now.saturating_sub(start) >= limit)
            {
                break;
            }

            let mut callback_error = None;
            let result = self.spin_once_capturing(poll_interval, &mut callback_error);
            total_callbacks += result.total();

            // phase-427 — the first error, and only the first: rclrs's
            // `Vec<RclrsError>` needs an allocator we do not have. The scope is
            // closed before returning so a caller that reads `is_spinning()`
            // after an error sees `false`, exactly as after a clean exit.
            if opts.stop_on_first_error
                && let Some(e) = callback_error
            {
                self.exit_spin_loop();
                return Err(NodeError::Transport(e));
            }

            if opts.max_callbacks.is_some_and(|max| total_callbacks >= max) {
                break;
            }

            if opts.only_next {
                break;
            }
        }

        self.exit_spin_loop();
        Ok(())
    }

    /// Execute one period with wall-clock overrun detection.
    ///
    /// Calls [`spin_once()`](Self::spin_once), measures wall-clock time, sleeps
    /// for the remainder if under budget.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let period = core::time::Duration::from_millis(10);
    /// let result = executor.spin_one_period_timed(period);
    /// if result.overrun {
    ///     log::warn!("Period overrun: {:?}", result.elapsed);
    /// }
    /// ```
    pub fn spin_one_period_timed(
        &mut self,
        period: core::time::Duration,
    ) -> super::types::SpinPeriodResult {
        let start_us = self.now_us();
        let result = self.spin_once(period);
        // With no clock there is nothing to measure and nothing to sleep off;
        // report zero elapsed and no overrun, which is what an unmeasured
        // period is.
        let elapsed = start_us
            .zip(self.now_us())
            .map(|(s, e)| core::time::Duration::from_micros(e.saturating_sub(s)))
            .unwrap_or_default();
        let overrun = elapsed > period;
        if !overrun && start_us.is_some() {
            platform_sleep(period - elapsed);
        }
        super::types::SpinPeriodResult {
            work: result,
            overrun,
            elapsed,
        }
    }

    /// Spin at a fixed rate with drift compensation. Blocks until halted.
    ///
    /// Uses wall-clock time to maintain the target rate. The next invocation
    /// time is accumulated (not reset to `now + period`) to prevent cumulative
    /// drift.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 100Hz control loop — blocks until halt() is called
    /// executor.spin_period(core::time::Duration::from_millis(10))?;
    /// ```
    pub fn spin_period(&mut self, period: core::time::Duration) -> Result<(), NodeError> {
        let period_us = period.as_micros().min(u64::MAX as u128) as u64;
        // Absolute next-deadline in the executor's own clock. issue 0709 — the
        // sibling of `spin`'s guard above: with no clock there is no
        // pacing, and the loop would run as fast as `spin_once` returns while
        // the caller believes it is running at `period`. A requested period
        // this build cannot honour is a configuration error, not a silent
        // busy-loop.
        let Some(start_us) = self.now_us() else {
            // issue 0709
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "spin_period: a period was requested but this build has no clock \
                 — install one with `ExecutorConfig::clock_us`"
            );
            return Err(NodeError::NotInitialized);
        };
        // phase-417 W4.c — after the clock guard, not before it: a call that
        // returns an error never spun, and must not report that it did. (This
        // also moved the cancel-flag clear past the guard, which is the same
        // correction.)
        // The declared endpoint inventory's first-spin check, returned.
        self.seal_inventory()?;
        self.enter_spin_loop();
        let mut next_us = Some(start_us + period_us);

        loop {
            if self.halt_flag.load(core::sync::atomic::Ordering::SeqCst) {
                break;
            }

            self.spin_once(period);

            if let Some(next) = next_us {
                // Jitter is recorded in `spin_once` above, which this loop
                // calls every iteration -- counting it here as well would
                // double every wake on this one driver.
                if let Some(now) = self.now_us()
                    && now < next
                {
                    platform_sleep(core::time::Duration::from_micros(next - now));
                }
                // Accumulate to prevent drift (not = now + period)
                next_us = Some(next + period_us);
            }
        }
        self.exit_spin_loop();
        Ok(())
    }
}

#[cfg(feature = "alloc")]
impl<'s> Executor<'s> {
    /// Move this Executor onto a fresh OS thread,
    /// apply a per-thread scheduling policy via the caller-supplied
    /// `apply_policy` function, and run the spin loop until
    /// `ThreadHandle::halt` fires.
    ///
    /// The function-pointer indirection on `apply_policy` lets the
    /// caller pass any platform's `PlatformScheduler::set_current_thread_policy`
    /// without forcing `Executor` to be generic over the platform —
    /// keeps the existing `Executor` type stable.
    ///
    /// Multi-executor preemption (the actual hard-RT win) comes from
    /// the OS scheduler — call `open_threaded` once per criticality
    /// sched task, each with its own policy / priority. The kernel handles
    /// preemption across executors; within a single executor,
    /// dispatch remains non-preemptive (110.A–C bucketed sets).
    ///
    /// # Safety
    ///
    /// Moves `self` across thread boundaries. `Executor` contains a
    /// raw `*mut session::ConcreteSession` when constructed via
    /// `from_session_ptr`; the caller must ensure that pointer's
    /// referent stays valid across the lifetime of the spawned thread
    /// and that no other thread mutates the session concurrently.
    /// `from_session` (Owned) is safer — `ConcreteSession` ownership
    /// transfers cleanly into the thread.
    #[cfg(feature = "alloc")]
    pub unsafe fn open_threaded(
        self,
        policy: nros_platform_api::SchedPolicy,
        apply_policy: fn(
            nros_platform_api::SchedPolicy,
        ) -> Result<(), nros_platform_api::SchedError>,
        spin_period: core::time::Duration,
    ) -> ThreadHandle
    where
        // phase-271 — the spawned thread owns `self` for an unbounded lifetime,
        // so its borrowed storage must be `'static` (a leaked/`static` backing —
        // the `alloc` convenience constructors or a program-lifetime region).
        's: 'static,
    {
        let halt = self.halt_flag.clone();
        // phase-359 W10 — a platform task, not `std::thread`. The two other
        // executor-owned workers moved earlier; this is the third and last, and
        // it is the one the ABI fits best: `open_threaded` exists to give a
        // spin loop an OS SCHEDULING POLICY, which is not something a build
        // without an OS was ever going to get from `std`.
        //
        // The closure becomes a heap context because the entry point crosses C
        // as `*mut c_void`. It is reclaimed by the trampoline on exit rather
        // than leaked: unlike a sched task, this loop RETURNS — that is what
        // `halt` is for.
        let ctx = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(ThreadedCtx {
            executor: self,
            policy,
            apply_policy,
            spin_period,
        }));
        // SAFETY: `ctx` stays live until the trampoline reclaims it, which
        // happens on the spawned task and only after the loop exits.
        let task = unsafe {
            nros_platform_api::task::PlatformTask::spawn(
                threaded_spin_trampoline,
                ctx as *mut core::ffi::c_void,
                OPEN_THREADED_STACK_BYTES,
                c"nros-exec".as_ptr(),
            )
        };
        let Some(task) = task else {
            // The platform refused (or cannot size) a task. Reclaim the
            // context and hand back a handle that owns nothing — `halt` and
            // `join` stay callable, which keeps the caller's shape identical to
            // the success path.
            //
            // SAFETY: nothing was spawned, so this pointer has no other owner.
            drop(unsafe { alloc::boxed::Box::from_raw(ctx) });
            return ThreadHandle { task: None, halt };
        };
        ThreadHandle {
            task: Some(task),
            halt,
        }
    }

    /// Wake the executor from another thread / ISR /
    /// signal handler.
    ///
    /// Sets the shared `wake_flag`. The next `spin_once` swap-clears the
    /// flag, skips the blocking wait on the primary session, and polls
    /// every session non-blockingly so whatever queued the wake is
    /// observed in a single iteration. Idempotent — multiple `wake()`
    /// calls collapse into one observed wake per `spin_once`.
    pub fn wake(&self) {
        self.wake_flag
            .store(true, core::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(feature = "alloc")]
impl<'s> Executor<'s> {
    /// Get a clone of the halt flag for use in signal handlers or other threads.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let halt = executor.halt_flag();
    /// std::thread::spawn(move || {
    ///     std::thread::sleep(Duration::from_secs(5));
    ///     halt.store(true, Ordering::SeqCst);
    /// });
    /// executor.spin(SpinOptions::default())?;
    /// ```
    pub fn halt_flag(&self) -> portable_atomic_util::Arc<portable_atomic::AtomicBool> {
        self.halt_flag.clone()
    }

    /// Clone of the shared wake flag for cross-thread
    /// use (signal handlers, foreign threads, future per-backend vtable
    /// wake hooks).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let wake = executor.wake_handle();
    /// std::thread::spawn(move || {
    ///     // ... compute something ...
    ///     // hand off to executor by setting the flag.
    ///     wake.store(true, Ordering::SeqCst);
    /// });
    /// loop { executor.spin_once(Duration::from_millis(100)); }
    /// ```
    pub fn wake_handle(&self) -> portable_atomic_util::Arc<portable_atomic::AtomicBool> {
        self.wake_flag.clone()
    }
}

/// Opaque per-platform timer handle. Stores the
/// raw platform handle (a boxed POSIX `timer_t`, FreeRTOS `TimerHandle_t`,
/// etc.) plus a destroy thunk so the
/// Executor can clean up without being generic over the platform.
///
/// Caller of `register_sporadic_timer` builds this via
/// `OpaqueTimerHandle::new(handle, destroy_fn)` after their
/// `PlatformTimer::create_periodic` call returns.
#[cfg(feature = "alloc")]
pub struct OpaqueTimerHandle {
    handle: *mut core::ffi::c_void,
    destroy_fn: extern "C" fn(*mut core::ffi::c_void),
}

#[cfg(feature = "alloc")]
unsafe impl Send for OpaqueTimerHandle {}
#[cfg(feature = "alloc")]
unsafe impl Sync for OpaqueTimerHandle {}

#[cfg(feature = "alloc")]
impl OpaqueTimerHandle {
    /// # Safety
    /// `handle` must be a live platform-specific timer handle that
    /// `destroy_fn` knows how to drop. Caller surrenders ownership
    /// of the underlying handle to the Executor.
    pub unsafe fn new(
        handle: *mut core::ffi::c_void,
        destroy_fn: extern "C" fn(*mut core::ffi::c_void),
    ) -> Self {
        Self { handle, destroy_fn }
    }
}

#[cfg(feature = "alloc")]
impl Drop for OpaqueTimerHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            (self.destroy_fn)(self.handle);
            self.handle = core::ptr::null_mut();
        }
    }
}

/// Handle returned from [`Executor::open_threaded`]. Holds the
/// spawned thread's join handle and a clone of the executor's halt
/// flag. Drop runs `halt() + join()` so the thread can't outlive the
/// handle.
#[cfg(feature = "alloc")]
pub struct ThreadHandle {
    task: Option<nros_platform_api::task::PlatformTask>,
    halt: portable_atomic_util::Arc<portable_atomic::AtomicBool>,
}

/// Default stack for an `open_threaded` spin loop. `std::thread`'s default was
/// 2 MiB; the executor's own storage is caller-carved and lives elsewhere, so
/// this carries call frames only — the same reasoning (and size) as the NuttX
/// sched task spawn, which measured this against a real RTOS default.
#[cfg(feature = "alloc")]
const OPEN_THREADED_STACK_BYTES: usize = 65536;

/// What [`Executor::open_threaded`] hands its task, in place of a closure's
/// captures. Owned by the trampoline, which reclaims it when the loop exits.
#[cfg(feature = "alloc")]
struct ThreadedCtx {
    executor: Executor<'static>,
    policy: nros_platform_api::SchedPolicy,
    apply_policy: fn(nros_platform_api::SchedPolicy) -> Result<(), nros_platform_api::SchedError>,
    spin_period: core::time::Duration,
}

/// The spawned spin loop.
///
/// # Safety
/// `arg` must be the `Box<ThreadedCtx>` raw pointer `open_threaded` created,
/// passed exactly once.
#[cfg(feature = "alloc")]
unsafe extern "C" fn threaded_spin_trampoline(
    arg: *mut core::ffi::c_void,
) -> *mut core::ffi::c_void {
    // SAFETY: the caller's contract — this is the pointer `open_threaded`
    // leaked, and the task is the only consumer of it.
    let mut ctx = unsafe { alloc::boxed::Box::from_raw(arg as *mut ThreadedCtx) };
    // Apply the requested OS scheduling policy to this fresh task. Failure is
    // reported but not propagated — a runtime that fails to lift to SCHED_FIFO
    // still spins correctly at SCHED_OTHER (just without RT guarantees).
    let _ = (ctx.apply_policy)(ctx.policy);
    // phase-417 W4.c — this loop owns its own iteration, so it is a spin and
    // must say so. NOT `enter_spin_loop()`: that clears the cancel flag, and
    // `open_threaded` hands the caller a `ThreadHandle` whose `halt()` may
    // already have fired before this task was scheduled. Raising `is_spinning`
    // without touching the cancel bit is the honest report here.
    ctx.executor
        .spinning
        .store(true, core::sync::atomic::Ordering::SeqCst);
    while !ctx.executor.is_halted() {
        ctx.executor.spin_once(ctx.spin_period);
    }
    ctx.executor.exit_spin_loop();
    core::ptr::null_mut()
}

#[cfg(feature = "alloc")]
impl ThreadHandle {
    /// Signal the spawned executor thread to stop. The thread exits
    /// on its next `spin_once` iteration.
    pub fn halt(&self) {
        self.halt.store(true, core::sync::atomic::Ordering::SeqCst);
    }

    /// Wait for the spawned task to exit. After `join`, calling it again is a
    /// no-op.
    ///
    /// Was `std::thread::Result<()>`, which carried a panic
    /// payload this can no longer produce: a platform task has no unwinding
    /// join. Same two outcomes, an error type that does not require `std` —
    /// the trade `signal_fd` already made in this campaign. `NotInitialized`
    /// means the platform refused to host the task at spawn time — nothing was
    /// started, so there is nothing to wait for. (An existing variant rather
    /// than a new one: `NodeError` is mapped across the C and C++ FFI, so a new
    /// variant is a gate-checked ABI change and this needs no new meaning.)
    pub fn join(mut self) -> Result<(), NodeError> {
        self.halt();
        match self.task.take() {
            Some(t) => {
                t.join();
                Ok(())
            }
            None => Err(NodeError::NotInitialized),
        }
    }
}

#[cfg(feature = "alloc")]
impl Drop for ThreadHandle {
    fn drop(&mut self) {
        self.halt.store(true, core::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.task.take() {
            t.join();
        }
    }
}

// SAFETY: Phase 110.D.b — `Executor` contains a raw `*mut
// session::ConcreteSession` only on the `from_session_ptr` (Borrowed)
// path; the `from_session` (Owned) path is plain Send-able. The
// `unsafe fn open_threaded` entry point documents the safety
// contract for Borrowed sessions; for Owned sessions the Send claim
// is unconditional.
// phase-359 W10 — `alloc`, not `std`: this assertion exists for
// `open_threaded`, which now hands the executor to a PLATFORM task. The
// crossing is the same one; only the thing doing the crossing changed.
#[cfg(feature = "alloc")]
unsafe impl<'s> Send for Executor<'s> {}

/// #6466 -- a pass's claim on its slots, released when the pass returns. The
/// pass returns holding the executor's lock, so the release is under it.
#[cfg(any(has_rmw, test))]
struct PassClaim<'e> {
    exec: *mut Executor<'e>,
    mask: super::slot_mask::SlotMask,
}

#[cfg(any(has_rmw, test))]
impl Drop for PassClaim<'_> {
    fn drop(&mut self) {
        // SAFETY: the pass that made the claim returns holding the lock, and
        // only the field is written through the raw pointer.
        unsafe {
            let claimed = core::ptr::addr_of_mut!((*self.exec).pass_claimed);
            *claimed = (*claimed).and_not(self.mask);
        }
    }
}

/// phase-509 P9b item 2 -- take the bits of `mask` out of the ready words and
/// leave the rest for the workers of the other bands. One swap per word for
/// the one-level worker's every-slot mask, as before.
#[cfg(any(has_rmw, test))]
#[allow(dead_code)] // no ready word without `alloc` + `rmw-cffi`
#[inline]
fn take_band_bits(
    words: &super::slot_mask::AtomicSlotMask,
    mask: super::slot_mask::SlotMask,
) -> super::slot_mask::SlotMask {
    if mask == super::slot_mask::SlotMask::ALL {
        words.take()
    } else {
        words.take_masked(mask)
    }
}

/// phase-509 P9b item 2 (RFC-0108 "As built in P9b") -- how a pass runs.
#[cfg(any(has_rmw, test))]
pub(crate) enum PassMode<'w> {
    /// `spin_once(&mut self)`: the executor's own worker; the lock, if one
    /// is installed, is held for the whole pass.
    Owned,
    /// The executor's own worker through a raw pointer
    /// ([`Executor::spin_once_shared`]): the lock is released around each
    /// user callback when it carries a thread identity.
    Shared,
    /// A band worker's pass ([`Executor::spin_band_once`]).
    Band(&'w mut super::scheduler::BandWorker),
}

/// #6379 -- a record linked into an executor's `running` list
/// (`exec_lock::Running`): a callback's window, or user code a pass runs
/// holding the lock. The record lives in the pass's frame, so it must leave
/// the list before that frame ends, on EVERY exit. Unlinking by hand after
/// the user code returned missed two: a panic unwinding out of a callback
/// (a host build with `panic = unwind`) and any early return a later edit
/// puts between the two calls. Either left the list pointing into a dead
/// frame, which the next `running_elsewhere` or
/// `calling_thread_in_user_code` read.
///
/// Dropping it unlinks the record. The lock must be held then: on the
/// normal path the pass drops it explicitly (after taking the lock back),
/// and on an unwind the window, declared after it, drops first and takes
/// the lock back.
pub(crate) struct RunningLink<'r, 's> {
    exec: *mut Executor<'s>,
    rec: *mut super::exec_lock::Running,
    _rec: core::marker::PhantomData<&'r mut super::exec_lock::Running>,
}

impl<'r, 's> RunningLink<'r, 's> {
    /// Link `rec` at the head of `exec`'s list.
    ///
    /// # Safety
    /// `exec` is the live executor, its lock held by the calling thread now
    /// and whenever the guard drops.
    unsafe fn link(exec: *mut Executor<'s>, rec: &'r mut super::exec_lock::Running) -> Self {
        let rec: *mut super::exec_lock::Running = rec;
        // SAFETY: the caller's contract; the list is touched only under the
        // lock, and read and written through raw places (a pass up the
        // stack may hold a reference to the executor).
        unsafe {
            (*rec).next = core::ptr::read(core::ptr::addr_of!((*exec).running));
            core::ptr::write(core::ptr::addr_of_mut!((*exec).running), rec);
        }
        Self {
            exec,
            rec,
            _rec: core::marker::PhantomData,
        }
    }
}

impl<'s> RunningLink<'_, 's> {
    /// Unlink now, through `exec`, a pointer the caller derived just before
    /// this call. A region that keeps using its own reference to the executor
    /// between the mark and the unmark releases through a pointer fresh from
    /// that reference, so the write does not go through one the reference
    /// has since outlived; the stored pointer serves only an exit that skips
    /// this call (an unwind, an early return).
    ///
    /// # Safety
    /// `exec` points at the same live executor, its lock held.
    unsafe fn release_via(mut self, exec: *mut Executor<'s>) {
        self.exec = exec;
    }
}

impl Drop for RunningLink<'_, '_> {
    fn drop(&mut self) {
        // SAFETY: `link`'s contract: the executor is live and its lock held;
        // every linked record is alive (each is unlinked by its own guard
        // before its frame ends).
        unsafe {
            let mut at: *mut *mut super::exec_lock::Running =
                core::ptr::addr_of_mut!((*self.exec).running);
            while !(*at).is_null() {
                if *at == self.rec {
                    *at = (*self.rec).next;
                    return;
                }
                at = core::ptr::addr_of_mut!((**at).next);
            }
        }
    }
}

impl<'s> Drop for Executor<'s> {
    fn drop(&mut self) {
        // Issue 0790 — a teardown that never went through `close()` still gets
        // its ordered shutdown hooks, and gets them in the SAME order. The C
        // API's `rclc_executor_fini` is exactly that path: it drops the
        // executor in place and leaves the session to `rclc_support_fini`, so
        // without this the whole facility would be silently inert for every C
        // entry. Entities are still live at the top of `drop` — the component
        // cells and the arena entries below are what tears them down — so this
        // is the last moment a pre-shutdown hook can do what it exists to do.
        //
        // After a normal `close()` both tables are already empty and these two
        // calls are a pair of `None` scans.
        self.run_shutdown_hooks(super::types::ShutdownPhase::Pre);
        // Phase 258 (Track 2, 2a) — release executor-owned component cells
        // first (before the arena entries), so a component's `drop`
        // trampoline can still touch its own (cell-owned) state. Each slot
        // owns a leaked `Arc<ComponentCell>`; its `drop` reconstitutes +
        // drops that Arc exactly once.
        for slot in self.component_slots.iter() {
            // SAFETY: `slot.state` is the leaked cell enrolled via
            // `enroll_component`; `slot.drop` is its matching trampoline, run
            // exactly once here (slots are not removed before Drop).
            unsafe {
                (slot.drop)(slot.state);
            }
        }
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        for meta in self.entries.iter().flatten() {
            // SAFETY: each entry was written by `ptr::write` in `add_*` and
            // has not been dropped yet. `drop_fn` matches the concrete type.
            unsafe {
                let data_ptr = arena_ptr.add(meta.offset);
                (meta.drop_fn)(data_ptr);
            }
        }
        // phase-556 W13 -- the runtime's `/rosout` writers are entities too:
        // dropped here, with the others, not when the node table drops after
        // the session field. A no-op after `close()`.
        #[cfg(feature = "rosout")]
        self.release_rosout();
        // Issue 0790 — the post-teardown half, after the entities are gone.
        // Same "already empty after `close()`" note as the pre pass above.
        self.run_shutdown_hooks(super::types::ShutdownPhase::Post);
        // Issue 1385 — LAST in the body, and that is the whole point: the
        // context the backend holds is `wake_ctx`, a field, so it is still
        // alive for every line above and is freed only after `drop` returns.
        // Clearing here is therefore the SHORTEST window in which a callback
        // can fire into live state, not the longest — entity teardown above
        // may still be talking to the backend.
        //
        // A no-op after `close()` (the latch), and a no-op for an executor
        // that never installed. For the C path this is the only clear there
        // is: `rclc_executor_fini` runs this `drop_in_place` and THEN
        // zero-fills the storage the callback pointed into.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        self.clear_wake_signal();
        // phase-467 Row 8 — and the graph-change target, before the box it
        // names is freed with this executor.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        self.clear_graph_change_signal();
    }
}

// Phase-573 W6, issue 2845.
/// An owned session carved OUTSIDE its owner:
/// in the backing, or in a slot beside it reached by raw field projection.
/// Built WITHOUT `alloc` too (no `Box`, static backings), which is the build
/// the inline session used to be shared from.
///
/// Run under Miri with Tree Borrows by `just check miri-executor-reentry`.
#[cfg(all(test, not(feature = "rmw-cffi")))]
// `&mut *&raw mut STATIC` is how a test takes a `static mut` backing: a direct
// reference to a `static mut` is refused, so the raw pointer is the point.
#[allow(clippy::deref_addrof)]
mod w6_owned_session_tests {
    use super::Executor;
    use crate::{
        executor::storage::{ExecutorSizing, OwnedSessionSlot},
        mock::MockSession,
    };
    use core::{mem::MaybeUninit, time::Duration};

    const OWNING: ExecutorSizing = ExecutorSizing::DEFAULT.owning();
    const OWNING_WORDS: usize = OWNING.u64_len();
    const BORROWING_WORDS: usize = ExecutorSizing::DEFAULT.u64_len();

    /// The session lives in the owner's backing, so the pointer a borrower
    /// holds is the backing's: the owner's writes, and moving the owner, leave
    /// it valid.
    #[test]
    fn a_carved_session_pointer_survives_its_owner_spinning() {
        static mut OWNER: [MaybeUninit<u64>; OWNING_WORDS] = [MaybeUninit::uninit(); OWNING_WORDS];
        static mut BORROWER: [MaybeUninit<u64>; BORROWING_WORDS] =
            [MaybeUninit::uninit(); BORROWING_WORDS];
        // SAFETY: each static is taken once, by this test, for its whole run.
        let mut primary =
            unsafe { Executor::from_session_in(MockSession::new(), &mut *&raw mut OWNER, OWNING) };
        let handle = primary
            .session_handle()
            .expect("a carved session is shared");
        // SAFETY: `primary` outlives `borrowed`.
        let mut borrowed = unsafe {
            Executor::open_with_session_handle_in(
                handle,
                &mut *&raw mut BORROWER,
                ExecutorSizing::DEFAULT,
            )
        };
        for _ in 0..2 {
            let _ = primary.spin_once(Duration::ZERO);
            let _ = borrowed.spin_once(Duration::ZERO);
        }
        // The owner moves; the session does not.
        let mut moved = primary;
        let _ = moved.spin_once(Duration::ZERO);
        let _ = borrowed.spin_once(Duration::ZERO);
        drop(borrowed);
    }

    /// The C++ context's shape: the session slot sits in a container beside
    /// the executor, the slot pointer comes from a raw field projection, and
    /// every guarded call later makes a whole `&mut` of the container
    /// (`CtxRef::deref_mut`). That reborrow is a child of the projection's tag,
    /// so the owner's next session write stays sound.
    #[test]
    fn a_projected_session_slot_survives_a_whole_context_reborrow() {
        #[repr(C)]
        struct Context {
            session_slot: OwnedSessionSlot,
            marker: u64,
        }
        static mut BACKING: [MaybeUninit<u64>; BORROWING_WORDS] =
            [MaybeUninit::uninit(); BORROWING_WORDS];
        static mut CONTEXT: MaybeUninit<Context> = MaybeUninit::uninit();
        let ctx_ptr = (&raw mut CONTEXT).cast::<Context>();
        // SAFETY: `ctx_ptr` points at the static; nothing else reaches it.
        unsafe { core::ptr::addr_of_mut!((*ctx_ptr).marker).write(0) };
        // The slot, by raw field projection: never through a reference.
        let slot =
            OwnedSessionSlot::as_raw(unsafe { core::ptr::addr_of_mut!((*ctx_ptr).session_slot) });
        // SAFETY: the backing is taken once; `slot` is a raw projection.
        let mut owner = unsafe {
            Executor::from_session_in_with_session_slot(
                MockSession::new(),
                &mut *&raw mut BACKING,
                ExecutorSizing::DEFAULT,
                slot,
            )
        };
        let _ = owner.spin_once(Duration::ZERO);
        for _ in 0..2 {
            // What `CtxRef::deref_mut` does on every guarded call.
            // SAFETY: no other reference to the context is live here.
            let whole: &mut Context = unsafe { &mut *ctx_ptr };
            whole.marker += 1;
            let _ = owner.spin_once(Duration::ZERO);
        }
        assert!(
            owner.session_handle().is_some(),
            "a slotted session is shared"
        );
    }

    /// Negative control for the test above, run by hand under Miri: the slot
    /// pointer derived THROUGH a `&mut Context` is a sibling of the next whole
    /// reborrow, which freezes it, and the next session write is UB that Miri
    /// reports. Ignored: it exists to fail.
    #[test]
    #[ignore = "negative control: must FAIL under `cargo miri test` with Tree Borrows"]
    fn control_a_slot_derived_through_a_reference_is_frozen_by_the_reborrow() {
        #[repr(C)]
        struct Context {
            session_slot: OwnedSessionSlot,
            marker: u64,
        }
        static mut BACKING: [MaybeUninit<u64>; BORROWING_WORDS] =
            [MaybeUninit::uninit(); BORROWING_WORDS];
        static mut CONTEXT: MaybeUninit<Context> = MaybeUninit::uninit();
        let ctx_ptr = (&raw mut CONTEXT).cast::<Context>();
        unsafe { core::ptr::addr_of_mut!((*ctx_ptr).marker).write(0) };
        // The defect: the slot pointer comes through a reference.
        let through_ref: &mut Context = unsafe { &mut *ctx_ptr };
        let slot = OwnedSessionSlot::as_raw(&mut through_ref.session_slot);
        let mut owner = unsafe {
            Executor::from_session_in_with_session_slot(
                MockSession::new(),
                &mut *&raw mut BACKING,
                ExecutorSizing::DEFAULT,
                slot,
            )
        };
        let _ = owner.spin_once(Duration::ZERO);
        for _ in 0..2 {
            let whole: &mut Context = unsafe { &mut *ctx_ptr };
            whole.marker += 1;
            let _ = owner.spin_once(Duration::ZERO);
        }
    }
}

/// Phase 274.W1 — borrowed-executor session sharing + active-groups gating.
///
/// Validates three primitives introduced for RFC-0015 Model 1:
/// - `session_handle` / `open_with_session_handle` (Borrowed session store —
///   the borrowed executor does not own or close the session on drop).
/// - `set_active_groups` + `group_active` (callback-group filter gating).
///
/// Uses `MockSession`; gated `not(feature = "rmw-cffi")` because the mock
/// session exists only there.
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
mod p274_w1_sched_task_executor_tests {
    use super::Executor;
    use crate::mock::MockSession;

    /// Phase-573 W3 -- a borrowed executor keeps working over the session
    /// pointer after its owner has spun and written the session through its
    /// own field: the pointer `session_ptr` hands out must stay valid, not be
    /// a child of a temporary reborrow the owner's next write disables.
    #[test]
    fn a_session_pointer_survives_its_owner_spinning() {
        let mut primary = alloc::boxed::Box::new(Executor::from_session(MockSession::new()));
        let handle = primary.session_handle().expect("a heap session is shared");
        // SAFETY: `primary` outlives `borrowed` and is not moved (boxed).
        let mut borrowed = unsafe { Executor::open_with_session_handle(handle) };
        for _ in 0..2 {
            let _ = primary.spin_once(core::time::Duration::ZERO);
            let _ = borrowed.spin_once(core::time::Duration::ZERO);
        }
        drop(borrowed);
    }

    /// Phase-573 W3/W6 -- an owned session held inline (its sizing carved no
    /// slot) is never shared: the handle is refused rather than handed out as
    /// a pointer the owner's next write would disable. A carved one is.
    #[test]
    fn an_inline_session_is_never_shared() {
        let mut primary = alloc::boxed::Box::new(Executor::from_session(MockSession::new()));
        assert!(
            primary.session_handle().is_some(),
            "a carved session is shared"
        );
        // SAFETY: no slot.
        primary.session = unsafe { super::SessionStore::owned(MockSession::new(), None) };
        assert!(
            primary.session_handle().is_none(),
            "an inline session is refused"
        );
        assert!(primary.session_ptr().is_none());
        // The owner itself still works over its inline session.
        let _ = primary.spin_once(core::time::Duration::ZERO);
    }

    #[test]
    fn session_handle_borrowed_executor_shares_session_ptr() {
        // Open the primary executor (session owner).
        let session = MockSession::new();
        let mut primary = Executor::from_session(session);

        // Record the primary's session pointer for later comparison.
        let primary_session_ptr = primary.session_ptr().expect("shared");

        // Get the opaque session handle (into_raw for C FFI; here we keep it raw).
        let handle = primary.session_handle().expect("a heap session is shared");

        // Open a second executor over the SAME session (Borrowed — does not own it).
        // SAFETY: `primary` (the session owner) outlives `borrowed` in this scope.
        let mut borrowed = unsafe { Executor::open_with_session_handle(handle) };

        // Both executors must expose the same session pointer.
        assert_eq!(
            primary.session_ptr().expect("shared"),
            borrowed.session_ptr().expect("shared"),
            "borrowed executor must share the primary's session pointer"
        );
        assert_eq!(
            borrowed.session_ptr().expect("shared"),
            primary_session_ptr,
            "session pointer must be stable across session_handle / open_with_session_handle"
        );

        // Drop the borrowed executor — the primary's session must remain valid.
        drop(borrowed);

        // Primary still exposes the same session pointer (session was NOT closed by drop).
        assert_eq!(
            primary.session_ptr().expect("shared"),
            primary_session_ptr,
            "primary session pointer must be unchanged after dropping the borrowed executor"
        );
    }

    /// An oversized group name is REFUSED and fails CLOSED.
    ///
    /// issue 1172 — this used to be `if s.push_str(g).is_ok()`, which dropped
    /// the name and left the sched task filtering on a set that silently lacked it.
    /// Two things are asserted because either alone would let the bug back:
    /// the call must REPORT the failure, and the resulting filter must accept
    /// NOTHING rather than fall back to the wildcard, which would be
    /// fail-open.
    #[test]
    fn an_oversized_group_name_is_refused_and_fails_closed() {
        let session = MockSession::new();
        let mut primary = Executor::from_session(session);
        let handle = primary.session_handle().expect("a heap session is shared");
        // SAFETY: primary outlives borrowed.
        let mut borrowed = unsafe { Executor::open_with_session_handle(handle) };

        // `GroupName` is `heapless::String<32>`.
        let too_long = "g".repeat(33);
        assert!(
            borrowed
                .set_active_groups(&[("n", "/", too_long.as_str())])
                .is_err(),
            "an oversized group name must be reported, not dropped"
        );
        assert!(
            !borrowed.group_active("n", "/", &too_long),
            "the name that did not fit must not be active"
        );
        assert!(
            !borrowed.group_active("n", "/", "anything-else"),
            "a refused filter must accept NOTHING — falling back to the \
             wildcard would run every callback on this sched task"
        );
    }

    #[test]
    fn set_active_groups_gates_group_active() {
        let session = MockSession::new();
        let mut primary = Executor::from_session(session);
        let handle = primary.session_handle().expect("a heap session is shared");

        // SAFETY: primary outlives borrowed.
        let mut borrowed = unsafe { Executor::open_with_session_handle(handle) };

        // Before gating: wildcard — every group is accepted.
        assert!(
            borrowed.group_active("n", "/", "ctrl"),
            "default (wildcard) must accept every group"
        );
        assert!(
            borrowed.group_active("n", "/", "telem"),
            "default (wildcard) must accept every group"
        );

        // Gate borrowed to only the "ctrl" group (one-sched-task filter).
        borrowed
            .set_active_groups(&[("n", "/", "ctrl")])
            .expect("fits");

        assert!(
            borrowed.group_active("n", "/", "ctrl"),
            "\"ctrl\" must be active after set_active_groups([\"ctrl\"])"
        );
        assert!(
            !borrowed.group_active("n", "/", "telem"),
            "\"telem\" must NOT be active when only \"ctrl\" is gated"
        );
        assert!(
            !borrowed.group_active("n", "/", "planning"),
            "\"planning\" must NOT be active when only \"ctrl\" is gated"
        );

        // Primary is unaffected (it still uses the wildcard).
        assert!(
            primary.group_active("n", "/", "telem"),
            "primary executor must remain unaffected (still wildcard)"
        );

        // Clear the filter on borrowed — back to wildcard.
        borrowed
            .set_active_groups(&[])
            .expect("the wildcard always fits");
        assert!(
            borrowed.group_active("n", "/", "telem"),
            "after clearing, borrowed must accept all groups again"
        );
    }

    #[test]
    fn session_handle_into_raw_from_raw_round_trip() {
        let session = MockSession::new();
        let mut primary = Executor::from_session(session);
        let session_ptr = primary.session_ptr().expect("shared");

        let handle = primary.session_handle().expect("a heap session is shared");
        let raw = handle.into_raw();

        // into_raw must return a non-null pointer matching the session address.
        assert!(!raw.is_null());
        assert_eq!(raw as *mut _, session_ptr);

        // from_raw must reconstruct a handle that opens the same borrowed executor.
        // SAFETY: primary still owns the session, raw is its address.
        let handle2 = unsafe { crate::executor::SessionHandle::from_raw(raw) };
        let mut borrowed = unsafe { Executor::open_with_session_handle(handle2) };
        assert_eq!(
            borrowed.session_ptr().expect("shared"),
            session_ptr,
            "from_raw reconstructed handle must open executor on the same session"
        );
    }
}

/// W3b.5 — snapshot the monitored publishers' counters before a dispatch
/// (only when a latency contract exists; otherwise a zeroed array that
/// `attribute_latency` never reads).
fn snapshot_pub_counts(
    table: &'static [super::monitor::MonitorSpec],
    active: bool,
) -> [u32; super::monitor::MAX_MONITORS] {
    let mut counts = [0u32; super::monitor::MAX_MONITORS];
    if active {
        for (k, spec) in table.iter().take(super::monitor::MAX_MONITORS).enumerate() {
            counts[k] = spec.cell.count.load(core::sync::atomic::Ordering::Relaxed);
        }
    }
    counts
}

/// W3b.5 — attribute one dispatch's elapsed time to every monitored
/// publisher whose counter advanced during it (an upper bound on the
/// node-path take → publish latency: the callback deserialized, ran, and
/// published within `elapsed_us`).
fn attribute_latency(
    table: &'static [super::monitor::MonitorSpec],
    active: bool,
    counts_before: &[u32; super::monitor::MAX_MONITORS],
    elapsed_us: u32,
) {
    if !active {
        return;
    }
    for (k, spec) in table.iter().take(super::monitor::MAX_MONITORS).enumerate() {
        if spec.max_latency_ms == 0 {
            continue;
        }
        let now = spec.cell.count.load(core::sync::atomic::Ordering::Relaxed);
        if now != counts_before[k] {
            spec.cell
                .max_latency_us
                .fetch_max(elapsed_us, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// W3b.5 — enforce the bound SC's deadline after a dispatch. A miss maps
/// through [`DeadlineAction`](super::sched_context::DeadlineAction):
/// `Warn`/`Skip`/`Fault` all report; `Skip` additionally masks the SC's
/// remaining callbacks for this cycle; `Fault` invokes the fault hook
/// (panic when none is registered).
/// phase-503 -- hand a route deadline verdict of `table[row]` to the reaction
/// hook, if one is installed (and the monitors are armed: the caller passes
/// `None` otherwise). Shared by the overdue check after the park and the
/// completion verdict of a late supervised route (`route_judge`).
fn call_route_reaction(
    hook: Option<(super::monitor::ReactionHookFn, *mut core::ffi::c_void)>,
    table: &[super::monitor::MonitorSpec],
    row: usize,
    v: &super::monitor::Violation,
    fired_at_us: u64,
) {
    let Some((f, ctx)) = hook else { return };
    let spec = &table[row];
    let ev = super::monitor::ReactionEvent {
        reaction_id: spec.reaction_id as u32,
        row: row as u32,
        rule_code: super::monitor::rule_code(v.rule),
        measured_ms: v.measured,
        declared_ms: v.declared,
        mechanism: spec.mechanism,
        fired_at_us,
    };
    // SAFETY: `f` and `ctx` were registered together through
    // `set_reaction_hook`, whose caller keeps `ctx` valid for the executor's
    // life; the event lives across the call.
    unsafe { f(&ev, ctx) };
}

/// phase-462 W3c -- [`call_route_reaction`] for a detected hazard: the event
/// names the hazard's reaction id and its index in the hazard table.
fn call_hazard_reaction(
    hook: Option<(super::monitor::ReactionHookFn, *mut core::ffi::c_void)>,
    spec: &super::monitor::HazardSpec,
    row: usize,
    v: &super::monitor::Violation,
    fired_at_us: u64,
) {
    let Some((f, ctx)) = hook else { return };
    let ev = super::monitor::ReactionEvent {
        reaction_id: spec.reaction_id as u32,
        row: row as u32,
        rule_code: super::monitor::rule_code(v.rule),
        measured_ms: v.measured,
        declared_ms: v.declared,
        mechanism: super::monitor::MECHANISM_EXECUTOR,
        fired_at_us,
    };
    // SAFETY: as `call_route_reaction` -- `f` and `ctx` were registered
    // together through `set_reaction_hook`.
    unsafe { f(&ev, ctx) };
}

// The deadline, the SC slot, the miss sinks and both fault paths, plus the
// fire time the reaction hook reports (play_launch phase 96 W4.2).
// #6572 -- `response_us` is the job's RESPONSE (dispatch end less release),
// not its execution: a deadline is relative to the release, so a callback
// that waited behind others and then ran briefly has missed it too.
#[allow(clippy::too_many_arguments)]
fn check_deadline_miss(
    sc: Option<&super::sched_context::SchedContext>,
    sc_idx: usize,
    response_us: u32,
    misses: &mut heapless::Vec<super::monitor::Violation, { super::monitor::MAX_VIOLATIONS }>,
    skipped_scs: &mut u64,
    fault_fn: Option<fn(&super::monitor::Violation)>,
    reaction_hook: Option<(super::monitor::ReactionHookFn, *mut core::ffi::c_void)>,
    fired_at_us: u64,
) -> bool {
    use super::sched_context::DeadlineAction;
    let Some(sc) = sc else { return false };
    let Some(deadline_us) = sc.deadline_us.get().map(|nz| nz.get()) else {
        return false;
    };
    if matches!(sc.deadline_action, DeadlineAction::Ignore) || response_us <= deadline_us {
        return false;
    }
    let v = super::monitor::Violation {
        rule: "deadline-miss-runtime",
        // Entries carry no name at this altitude; the SC slot stands in.
        fqn: "sched-context",
        measured: response_us,
        declared: deadline_us,
        level: "",
    };
    match sc.deadline_action {
        DeadlineAction::Ignore => {}
        DeadlineAction::Warn => {
            let _ = misses.push(v);
        }
        DeadlineAction::Skip => {
            if sc_idx < 64 {
                *skipped_scs |= 1u64 << sc_idx;
            }
            let _ = misses.push(v);
        }
        DeadlineAction::Fault => {
            if let Some(f) = fault_fn {
                f(&v);
                let _ = misses.push(v);
            } else if let Some((f, ctx)) = reaction_hook {
                // phase-503 — the reaction hook is the fault path a C or C++
                // image can install; reaction id 0, the SC slot as the row.
                let ev = super::monitor::ReactionEvent {
                    reaction_id: super::monitor::REACTION_NONE as u32,
                    row: sc_idx as u32,
                    rule_code: super::monitor::rule_code(v.rule),
                    measured_ms: response_us / 1_000,
                    declared_ms: deadline_us / 1_000,
                    mechanism: super::monitor::MECHANISM_EXECUTOR,
                    fired_at_us,
                };
                // SAFETY: as in `check_route_deadlines`.
                unsafe { f(&ev, ctx) };
                let _ = misses.push(v);
            } else {
                panic!(
                    "nros: deadline fault — a job responded {response_us} us after its release, past a {deadline_us} us deadline"
                );
            }
        }
    }
    // #6328 -- the rule fired: the dispatch's counters count an overrun.
    true
}

// Timer-accounting clock default (issue: no_std sched tasks with no `clock_us`
// credited each spin the REQUESTED timeout — spin.rs `delta_us` fallback —
// so shared-session wakes made low-rate timers fire early (a 100 ms timer
// at ~67 ms on Zephyr native_sim) and tick rounding made fast tiers fire
// late. Measured on that native_sim image; mechanism documented at the
// fallback site.)
//
// Every platform port exports `nros_platform_clock_ns` through the same
// linkage contract the wake primitives rely on (`nros_platform_export_clock!`
// in nros-platform-cffi), so an rmw-cffi no_std build can safely default the
// executor clock to it; `ExecutorConfig::clock_us` stays as an override.
#[cfg(feature = "rmw-cffi")]
unsafe extern "C" {
    fn nros_platform_clock_ns() -> u64;
}

#[cfg(feature = "rmw-cffi")]
fn default_platform_clock_us() -> u64 {
    // SAFETY: bare query of the platform's monotonic ns counter; the symbol
    // is guaranteed by whichever platform port linked the binary (the same
    // contract `nros_platform_wake_*` already depends on).
    //
    // RFC-0073 made the ABI nanoseconds; the executor's own accounting is
    // still microseconds (`clock_us_fn`, `delta_us`), so the division lives
    // here rather than being pushed into every port.
    unsafe { nros_platform_clock_ns() / 1_000 }
}

/// Sleep, through the platform ABI.
///
/// phase-359 W10 — the spin loops used `std::thread::sleep`. Every port already
/// exports `nros_platform_sleep_us` (the ABI's own pacing primitive, the one an
/// RTOS build has always used), so a hosted loop and an embedded one now pace
/// the same way. The µs entry point is used rather than `_ms` because
/// `spin_one_period_timed` sleeps off a remainder, which rounds badly at
/// millisecond granularity on short periods.
#[cfg(feature = "alloc")]
pub(crate) fn platform_sleep(d: core::time::Duration) {
    unsafe extern "C" {
        fn nros_platform_sleep_us(us: usize);
    }
    let us = d.as_micros().min(usize::MAX as u128) as usize;
    if us == 0 {
        return;
    }
    // SAFETY: a bare pacing call with no pointer arguments, guaranteed by
    // whichever port linked the binary — the same contract the clock and wake
    // symbols in this file already rely on.
    unsafe { nros_platform_sleep_us(us) }
}

/// A monotonic µs reader, or `None` when this build has no clock at all.
///
/// phase-359 W10 — one provider, chosen by what is LINKED rather than by which
/// flavour the crate was built in. W4 unified the executor's clock ACCESSOR and
/// said the provider was the last piece; this is it.
///
/// `rmw-cffi` means a platform port is linked, and every port exports
/// `nros_platform_clock_ns` under the same contract the wake primitives use —
/// so a hosted build reads the same counter an embedded one does, instead of
/// `Instant` on one and the platform on the other. `Instant` survives only
/// where there is no port to ask: `std` without `rmw-cffi`.
///
/// phase-359 W10 follow-up — this comment claimed the metadata PROBE was that
/// configuration, and **it is not**. The probe's generated manifest deps
/// `nros-platform-cffi` with `posix-c-port` (issue 0288 layer 5, so it links),
/// and its `nros` resolves with `rmw-cffi` ON — feature-unified from the
/// component's board crate. Measured on a real probe tree: `alloc default
/// macros rmw-cffi ros-humble std`. It takes the PORT arm.
///
/// What is real: `nros-rmw-metadata` and `nros-tests` do resolve `nros` with
/// `std` and no `rmw-cffi`, and have no port crate in their graphs. But nothing
/// in either uses this arm — deleting it and building the workspace
/// `--all-targets` is clean, and there is no in-tree caller of
/// `nros::time::now` at all. So the arm serves an OUT-OF-TREE contract only: a
/// consumer with `std`, no `rmw-cffi`, and its own `Session`.
pub(crate) fn default_clock_us_fn() -> Option<fn() -> u64> {
    #[cfg(feature = "rmw-cffi")]
    {
        Some(default_platform_clock_us)
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        None
    }
}

// =============================================================================
// phase-425 W3b — the `/clock` time source's executor half.
//
// Its OWN impl block, gated on `sim-time`, because the methods were first
// written next to `declare_parameter` — which lives in a
// `#[cfg(feature = "param-store")]` block, so `reconcile_ros_time_source`
// silently disappeared in every combo without parameter services, including the
// one `spin_once` calls it from.
// =============================================================================
#[cfg(all(feature = "sim-time", any(has_rmw, test)))]
impl<'s> Executor<'s> {
    /// phase-425 W3b — bring the `/clock` subscription in line with the last
    /// requested `use_sim_time`.
    ///
    /// Called at the head of every spin, and cheap when there is nothing to do:
    /// the common case is one bool comparison. It is a RECONCILE rather than an
    /// action at the request site because the request routinely arrives before
    /// there is a node to hang the subscription on — `nros::main!` emits
    /// `apply_param_services` before its per-node `register` calls, by design,
    /// so the store exists when each cell is created.
    ///
    /// Turning it off stops SAMPLES from being installed; the subscription
    /// itself stays, because the executor has no entity removal and inventing
    /// one for this would be a much larger change than the switch is worth. The
    /// gate is `time_source::set_active`, which the subscription callback reads.
    ///
    /// Turning it off also does NOT clear the override: a node that stops
    /// listening keeps the last simulated time rather than jumping back to the
    /// wall clock, which every ROS-time timer would otherwise absorb as a
    /// backwards jump.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) fn reconcile_ros_time_source(&mut self) {
        // An executor nobody told about `use_sim_time` has NO opinion, and the
        // gate is process-global, so writing its default here is not a no-op --
        // it is one executor overruling another. Say nothing until asked.
        if !self.sim_time_stated {
            return;
        }
        if self.sim_time_requested == crate::time_source::is_active()
            && (!self.sim_time_requested || self.sim_time_source.is_some())
        {
            return;
        }
        crate::time_source::set_active(self.sim_time_requested);
        if !self.sim_time_requested {
            // phase-430 W1 — the source is no longer wanted, so its silence is
            // no longer a symptom. Disarming here (rather than only re-arming
            // on attach) is what makes a later re-attach start a FRESH
            // interval: the watch that was counting is put down, not paused.
            self.sim_time_silence.disarm();
            return;
        }
        if self.sim_time_source.is_none() {
            // No node yet — stay pending and try again next spin. Not an error:
            // it is the ordinary order of a generated entry, which declares
            // parameters before it registers components.
            if self.nodes.is_empty() {
                return;
            }
            self.sim_time_installing = true;
            let installed = self.install_ros_time_source(
                super::node_record::NodeId::PRIMARY,
                crate::time_source::CLOCK_TOPIC,
            );
            self.sim_time_installing = false;
            if let Ok(handle) = installed {
                self.sim_time_source = Some(handle);
                // phase-430 W1 — the interval starts HERE, at attach, and not
                // at construction: before the subscription exists there is
                // nothing to be silent about, so counting from boot would
                // accuse an image that spent the interval bringing a transport
                // up.
                self.sim_time_silence.arm();
            }
        } else {
            // Re-attached: `use_sim_time` went false and back to true while the
            // subscription (which the executor cannot remove) stayed. W1 asks
            // for the one-shot to reset in exactly this case.
            self.sim_time_silence.arm();
        }
    }

    /// phase-430 W1 — credit one spin's elapsed time to the silence watch and
    /// emit the diagnostic if this is the spin that crosses the threshold.
    ///
    /// `delta_us` is the executor's OWN per-spin elapsed measure — the same one
    /// every wall timer on this executor accumulates, including its "no clock,
    /// credit the requested timeout" fallback. See
    /// [`SILENCE_WARN_US`](crate::time_source::SILENCE_WARN_US) for why that is
    /// the unit and not a spin count or an independent wall clock.
    ///
    /// Scope: the source the EXECUTOR installed for `use_sim_time`. An
    /// application that calls
    /// [`Node::install_ros_time_source`](super::node::Node::install_ros_time_source)
    /// directly is not watched, because the line this would print names
    /// `use_sim_time`, and that application never set it — the honest
    /// diagnostic for the explicit path would be a different sentence, and
    /// inventing one nobody asked for is how a warning becomes noise.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    fn note_sim_time_silence(&mut self, delta_us: u64) {
        if self.sim_time_silence.tick(
            delta_us,
            nros_core::clock::Clock::is_ros_time_override_active(),
        ) {
            crate::time_source::report_silence(crate::time_source::CLOCK_TOPIC);
        }
    }

    /// How many times this executor has reported that
    /// `use_sim_time` is on with no `/clock` sample.
    ///
    /// The count rather than a bool, and an accessor rather than a log grep: a
    /// diagnostic whose contract is "exactly once" needs an assertion that can
    /// tell one from two, and a log sink is not present on every target that
    /// runs the test. It is also the question an application supervising its
    /// own configuration would ask.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub fn sim_time_silence_warnings(&self) -> u32 {
        self.sim_time_silence.reports()
    }

    /// phase-425 W3b — re-read `use_sim_time` from the parameter store.
    ///
    /// Called after a parameter service actually handled something, which is
    /// what makes a runtime `ros2 param set <node> use_sim_time true` work
    /// without a per-spin scan of the store.
    ///
    /// phase-430 W3 / issue 1202 — the declaration path calls it too, through
    /// `note_reserved_parameter`, once the store has accepted the write. It
    /// used to record the value directly from the caller's argument, which is
    /// the same thing only while the store never refuses. One read for both
    /// paths; a second spelling is the drift this function exists to prevent.
    /// `pub(crate)` for the same reason: a test that changes the store directly
    /// needs the entry point a parameter service uses, not a copy of it.
    #[cfg(all(feature = "sim-time", feature = "param-store", any(has_rmw, test)))]
    pub(crate) fn refresh_use_sim_time_from_store(&mut self) {
        // phase-426 W1 — the store is keyed by NODE, and the simulated clock is
        // not. This function is where those two facts meet, so the rule is
        // stated here rather than left to whichever call site got there first.
        //
        // `use_sim_time` is a per-node parameter in ROS 2, and rclcpp means it:
        // every `Node` builds its own `TimeSource` over its own `Clock`, so two
        // nodes composed into one process CAN be configured differently and
        // stamp messages from different clocks at the same instant. This tree
        // deliberately does not follow that (phase-425): "the override is
        // process-global — one simulated clock per image, the model
        // `nros_core::Clock` already documents — so there is nothing to attach
        // to and nothing to fan out." That is the right trade for an image with
        // a fixed RAM budget, and it makes "whose `use_sim_time`?" a question
        // rclcpp never has to answer and this executor now does.
        //
        // ANY node asking arms the one source. Two reasons, and the second is
        // the binding one:
        //
        //   * it is the only rule the CALLERS can implement. `note_param_
        //     services_ran` fires after a runtime `ros2 param set` and knows
        //     only that N requests were handled — not which node was written.
        //     A last-writer-wins rule would need a writer identity that does
        //     not reach here, so it would silently degrade to "whatever node 0
        //     says", which is the default-to-primary bug phase-426 W1 exists to
        //     remove.
        //   * one node still wanting simulated time is a reason to keep the
        //     source attached, and detaching is the destructive direction:
        //     phase-425 already records that turning it off "stops SAMPLES, not
        //     the subscription", precisely so a mid-run change does not read as
        //     a clock jump.
        //
        // The scan is over the executor's own node table, which is the same
        // `u8` index space `NodeKey` wraps, so there is one node identity here
        // and not two.
        let Some(params) = self.params.as_deref() else {
            return;
        };
        let mut stated = false;
        let mut enable = false;
        // A `NodeId` IS the index into this table (`NodeId::index`), so the
        // enumeration is the key space — no second derivation of the number.
        //
        // `.max(1)` because `NodeId::PRIMARY` is IMPLICIT: the executor's node
        // table starts empty and a parameter can be declared on the primary
        // node before any `create_node` puts a record in it. Scanning only the
        // table would then find nothing and leave `sim_time_stated` false, so a
        // `use_sim_time` declared before the first node would never arm the
        // source — which `use_sim_time_attaches_and_detaches_the_clock_source`
        // catches, since its whole first half runs while "there is still no
        // node". Slot 0 is always a legitimate key; at worst the lookup misses.
        for idx in 0..self.nodes.len().max(1) {
            let key = nros_params::NodeKey::new(idx as u8);
            if let Some(v) = params
                .server
                .get_bool(key, crate::time_source::USE_SIM_TIME_PARAM)
            {
                stated = true;
                enable |= v;
            }
        }
        if stated {
            self.sim_time_requested = enable;
            self.sim_time_stated = true;
        }
    }

    /// The installed `/clock` subscription, if any.
    ///
    /// The HANDLE rather than a bool, because "did we subscribe twice" is the
    /// question a reconciliation loop has to be able to answer: a second
    /// registration takes a new slot, so a stable handle across spins is the
    /// evidence that the loop is idempotent.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub fn ros_time_source_handle(&self) -> Option<HandleId> {
        self.sim_time_source
    }

    /// Whether a `/clock` subscription is currently installed.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub fn ros_time_source_installed(&self) -> bool {
        self.sim_time_source.is_some()
    }

    /// phase-425 W3 — subscribe `topic` and install every sample as this
    /// image's ROS time. The registration behind
    /// [`Node::install_ros_time_source`](super::node::Node::install_ros_time_source)
    /// and behind the `use_sim_time` reconciliation, so both spell the QoS and
    /// the conversion exactly once.
    #[cfg(all(feature = "sim-time", any(has_rmw, test)))]
    pub(crate) fn install_ros_time_source(
        &mut self,
        node_id: super::node_record::NodeId,
        topic: &str,
    ) -> Result<HandleId, NodeError> {
        let handle = create_clock_sub(self, node_id, topic)?;
        Ok(handle)
    }
}

/// phase-556 W11 -- create the executor's `/clock` subscription:
/// `rosgraph_msgs/msg/Clock` on `topic`, with [`QoSProfile::clock_default`],
/// installing each sample as the image's ROS time while `use_sim_time` holds.
///
/// The ONE creation site `check-infra-queryable-counts` holds
/// [`CLOCK_SUBSCRIPTIONS`](crate::time_source::CLOCK_SUBSCRIPTIONS) to, once
/// per executor: the `use_sim_time` reconciliation creates it at most once
/// (`sim_time_source`), and the sizing reserves that one whenever the image
/// carries the `sim_time` capability.
///
/// Out of line and cold (issue 2968): `Executor::pass` reaches this through
/// the `use_sim_time` reconciliation in its prelude, and inlined there it put
/// the subscription's registration (a 644 B backend handle, moved and dropped
/// by value, three times over) into the frame of every pass, for a path that
/// runs at most once per executor. It was 4,512 B on the NuttX isr-wake image.
#[cfg(all(feature = "sim-time", any(has_rmw, test)))]
#[cold]
#[inline(never)]
fn create_clock_sub(
    exec: &mut Executor<'_>,
    node_id: super::node_record::NodeId,
    topic: &str,
) -> Result<HandleId, NodeError> {
    exec.register_subscription_buffered_on::<
            nros_rosgraph_msgs::msg::Clock,
            _,
            { crate::config::DEFAULT_RX_BUF_SIZE },
        >(
            node_id,
            topic,
            QoSProfile::clock_default(),
            |msg: &nros_rosgraph_msgs::msg::Clock| {
                // The `use_sim_time` gate is read HERE rather than by removing
                // the subscription, because there is no entity removal. An
                // image that never touches `use_sim_time` and installs the
                // source explicitly is active by default.
                if !crate::time_source::is_active() {
                    return;
                }
                if let Some(nanos) =
                    crate::time_source::override_nanos(msg.clock.sec, msg.clock.nanosec)
                {
                    nros_core::clock::Clock::set_ros_time_override(nanos);
                }
            },
            None, // no group — node default
            None, // the configured default RX buffer, unchanged
        )
}

// ============================================================================
// phase-417 W4.c — cancel / is_spinning
// ============================================================================
//
// Same gate as `executor::tests`, exactly: `ConcreteSession` is `MockSession`
// only while no rmw-* feature is unified in (see `executor/mod.rs`), and
// `from_session_with` / `halt_flag` are `alloc`. No `std` gate — `cfg(test)`
// already means a hosted harness, which is why `lib.rs` brings `std` in under
// `test` as well. (It said "exactly" while missing `alloc`, and `std` was not in
// scope: 20 errors, hidden by feature unification under `--workspace`.)
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
mod cancel_tests {
    use super::Executor;
    use crate::{executor::types::ExecutorConfig, mock::MockSession};

    /// The core has no default clock and says so (issue 0709), so a test that
    /// measures elapsed time brings its own — the same seam a board uses.
    fn test_clock_us() -> u64 {
        use std::{sync::OnceLock, time::Instant};
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
    }

    fn executor() -> Executor<'static> {
        let cfg = ExecutorConfig::default().clock_us(test_clock_us);
        Executor::from_session_with(MockSession::new(), &cfg)
    }

    /// A fresh executor is neither cancelled nor spinning — the two questions
    /// are independent, and this is the state where both answers are `false`.
    #[test]
    fn a_fresh_executor_is_neither_cancelled_nor_spinning() {
        let exec = executor();
        assert!(!exec.is_halted(), "nothing has asked it to stop");
        assert!(!exec.is_spinning(), "no spin loop is running");
    }

    /// `cancel()` raises the request bit without starting or stopping anything.
    #[test]
    fn cancel_requests_without_spinning() {
        let exec = executor();
        exec.cancel();
        assert!(exec.is_halted(), "cancel() must be observable immediately");
        assert!(
            !exec.is_spinning(),
            "cancel() must not make a non-spinning executor claim to spin"
        );
    }

    /// The load-bearing one: `cancel()` from a peer thread TERMINATES a running
    /// `spin`, `is_spinning()` is true while the loop runs, and false
    /// once it has returned.
    ///
    /// The peer asserts `is_spinning()` from OUTSIDE the spinning thread, which
    /// is the whole point of the observable — it is what a signal handler or a
    /// supervisor sees.
    #[test]
    fn cancel_terminates_a_spin_and_is_spinning_tracks_it() {
        use std::{
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
            time::{Duration, Instant},
        };

        use crate::executor::cancel_peer::CancelPeer;

        let mut exec = executor();
        assert!(!exec.is_spinning());

        // `Executor` is not `Sync`, so the peer thread cannot hold a reference
        // to it. It observes and drives through the two flag handles instead —
        // which is the supported cross-thread surface (`halt_flag()`), and
        // keeps this test on the same seam a signal handler uses.
        //
        // The peer RE-ASSERTS the cancel until the spin returns (issue 2981):
        // `spin` clears the flag on entry, so a single store made before this
        // thread reached the loop was lost and the test hung for 2400 s.
        let saw_spinning = Arc::new(AtomicBool::new(false));
        let saw_spinning_peer = Arc::clone(&saw_spinning);

        let started = Instant::now();
        let peer = CancelPeer::after_with(exec.halt_flag(), Duration::from_millis(50), move || {
            saw_spinning_peer.store(true, Ordering::SeqCst);
        });

        exec.spin(crate::executor::types::SpinOptions::default())
            .expect("an untimed spin runs until cancelled");
        let elapsed = started.elapsed();

        peer.finish();

        assert!(
            saw_spinning.load(Ordering::SeqCst),
            "the peer must have run before spin returned"
        );
        assert!(
            !exec.is_spinning(),
            "is_spinning() must be false once the loop has returned"
        );
        assert!(
            exec.is_halted(),
            "the cancel request survives the loop it ended"
        );
        // LOWER bound too: a spin that never waited would prove nothing about
        // termination. The peer sleeps 50 ms before cancelling.
        assert!(
            elapsed >= Duration::from_millis(40),
            "spin returned in {elapsed:?} — it cannot have spun"
        );
        // ...and an UPPER bound, because "terminated" is the claim: without the
        // cancel check this loop never returns and the test would hang rather
        // than fail. 10 s is far past any scheduling noise.
        assert!(
            elapsed < Duration::from_secs(10),
            "spin took {elapsed:?} to observe the cancel"
        );
    }

    /// `is_spinning()` is true from INSIDE the loop. Read from a timer callback,
    /// which is the only place the executor is genuinely mid-spin, and asserted
    /// after the loop so a callback that never fired cannot pass silently.
    #[test]
    fn is_spinning_is_true_inside_the_loop() {
        use std::time::Duration;

        let mut exec = executor();
        // `only_next` runs exactly one iteration, so this is a single poll
        // inside a spin scope — bounded, no thread, no clock dependency beyond
        // the one the fixture installs.
        assert!(!exec.is_spinning());
        exec.spin(crate::executor::types::SpinOptions::spin_once())
            .expect("a single-iteration spin must succeed");
        assert!(
            !exec.is_spinning(),
            "the scope must close when the loop returns"
        );

        // The inside-the-loop reading needs a second thread to do it, because
        // the spinning thread is blocked in the loop and `Executor` is `!Sync`
        // so no `&Executor` may cross. What crosses is a pointer to the one
        // atomic, which is the same thing the C and C++ APIs hold: they observe
        // `is_spinning` through a raw executor handle, and that is the case this
        // flag exists to serve.
        struct FlagPtr(*const portable_atomic::AtomicBool);
        // SAFETY: the pointee is an `AtomicBool`, which is `Sync`; the only
        // operation performed through it is a relaxed-or-stronger load. The
        // executor outlives the thread — `peer.join()` below happens before
        // `exec` is dropped at the end of the test.
        unsafe impl Send for FlagPtr {}

        let observed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let spinning_bit_seen = std::sync::Arc::clone(&observed);
        let flag = FlagPtr(&exec.spinning as *const portable_atomic::AtomicBool);
        // Watch for up to 10 s, then cancel — and keep cancelling until the
        // spin returns (issue 2981). A single store after a bounded watch was
        // lost whenever this thread reached `spin` after the watch ran out,
        // because `spin` clears the flag on entry; the test then hung instead
        // of failing on `observed`.
        let peer = crate::executor::cancel_peer::CancelPeer::after_with(
            exec.halt_flag(),
            Duration::ZERO,
            move || {
                let flag = flag;
                for _ in 0..5000 {
                    // SAFETY: see the `unsafe impl Send` above.
                    if unsafe { &*flag.0 }.load(core::sync::atomic::Ordering::SeqCst) {
                        spinning_bit_seen.store(true, std::sync::atomic::Ordering::SeqCst);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            },
        );

        exec.spin(crate::executor::types::SpinOptions::default())
            .expect("an untimed spin runs until cancelled");
        peer.finish();

        assert!(
            observed.load(std::sync::atomic::Ordering::SeqCst),
            "is_spinning() must read true while spin is running"
        );
    }

    /// `spin_period` maintains the same scope, and a period this build cannot
    /// pace is an error that must NOT leave the executor claiming to spin.
    #[test]
    fn spin_period_with_no_clock_leaves_is_spinning_false() {
        let mut exec = executor();
        exec.clock_us_fn = None;
        let err = exec
            .spin_period(core::time::Duration::from_millis(10))
            .expect_err("a period with no clock must fail (issue 0709)");
        assert_eq!(err, crate::NodeError::NotInitialized);
        assert!(
            !exec.is_spinning(),
            "a spin that never started must not report that it did"
        );
    }

    /// Entering a spin CLEARS a stale cancel: a cancel requested before this
    /// spin is not a cancel of this spin. Documents the ADOPT-BOUNDED envelope's
    /// one sharp edge.
    #[test]
    fn entering_a_spin_clears_a_stale_cancel() {
        let exec = executor();
        exec.cancel();
        assert!(exec.is_halted());
        exec.enter_spin_loop();
        assert!(
            !exec.is_halted(),
            "a cancel raised before the loop started must not end it instantly"
        );
        assert!(exec.is_spinning());
        exec.exit_spin_loop();
        assert!(!exec.is_spinning());
    }
}

/// phase-509 P9b item 3 (RFC-0108 D7) -- the arrival path wakes only the
/// worker whose band holds the slot.
// Issue 2727 -- a guard condition handle keeps the executor's wake state
// alive. The handle held a raw pointer to the `WakeCtx` whose last `Arc` the
// executor drops, so `trigger` after `drop(executor)` called the wake callback
// on freed memory, from safe code. `executor::tests` does not build with
// `rmw-cffi` (it needs `MockSession`), so these hold the handle to what
// `register_guard_condition_on` gives it: the executor's `Arc`, cloned.
#[cfg(all(test, feature = "alloc", feature = "rmw-cffi"))]
mod guard_wake_ctx_tests {
    use super::*;
    use portable_atomic_util::Arc;

    /// The executor's side: the one `Arc` it owns, as `wake_ctx_ptr` builds it.
    fn executor_wake_ctx() -> Arc<WakeCtx> {
        Arc::new(WakeCtx::new(
            Arc::new(portable_atomic::AtomicBool::new(false)),
            None,
        ))
    }

    /// A handle wired the way `register_guard_condition_on` wires it.
    fn handle_on<'a>(
        flag: &'a portable_atomic::AtomicBool,
        ctx: &Arc<WakeCtx>,
    ) -> GuardCondition<'a> {
        // SAFETY: `flag` outlives the handle (`'a`).
        let mut g = unsafe { GuardCondition::new(flag) };
        g.set_wake_cb(
            nros_rmw_runtime_wake_cb,
            nros_rmw_runtime_wake_cb_from_isr,
            ctx.clone(),
        );
        g
    }

    #[test]
    fn a_guard_condition_keeps_the_wake_state_alive_past_its_executor() {
        let arena_flag = portable_atomic::AtomicBool::new(false);
        let owned = executor_wake_ctx();
        let wake_flag = owned.flag.clone();
        let handle = handle_on(&arena_flag, &owned);
        let weak = Arc::downgrade(&owned);

        // The executor drops its `Arc` (`Executor::drop`).
        drop(owned);
        assert!(
            weak.upgrade().is_some(),
            "the handle holds the wake state past its executor"
        );

        handle.trigger();
        assert!(arena_flag.load(portable_atomic::Ordering::SeqCst));
        assert!(
            wake_flag.load(portable_atomic::Ordering::SeqCst),
            "the trigger after the executor is gone reaches the state the handle holds"
        );

        let second = handle.clone();
        drop(handle);
        assert!(weak.upgrade().is_some(), "a clone holds it too");
        drop(second);
        assert!(
            weak.upgrade().is_none(),
            "the last handle releases it: nothing else kept it"
        );
    }

    #[test]
    fn a_guard_condition_is_one_pointer_of_wake_state() {
        // The C and C++ opaque storage is sized from this type; the `Arc`
        // took the raw pointer's place, not a second word.
        assert_eq!(
            core::mem::size_of::<Option<Arc<WakeCtx>>>(),
            core::mem::size_of::<*mut core::ffi::c_void>()
        );
    }
}

#[cfg(all(test, feature = "alloc", feature = "rmw-cffi"))]
mod band_wake_routing_tests {
    use super::{
        super::{scheduler::BandWaiter, slot_mask::SlotMask},
        WakeCtx,
    };
    use core::ffi::c_void;
    use portable_atomic::{AtomicUsize, Ordering};

    static WOKEN: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

    unsafe extern "C" fn wake(ctx: *mut c_void) {
        WOKEN[ctx as usize].fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn wait(_ctx: *mut c_void, _us: u64) -> i32 {
        0
    }

    static THREAD_WAKES: AtomicUsize = AtomicUsize::new(0);
    static ISR_WAKES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn thread_wake(_ctx: *mut c_void) {
        THREAD_WAKES.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn isr_wake(_ctx: *mut c_void) {
        ISR_WAKES.fetch_add(1, Ordering::SeqCst);
    }

    // Issue 2696.
    /// An interrupt-path wake reaches every band worker through its
    /// `wake_from_isr` and never through its thread `wake`, which on
    /// FreeRTOS is `xSemaphoreGive` and must not run in an interrupt
    /// handler. The thread path is the negative control: it uses `wake`.
    #[test]
    fn an_isr_wake_uses_only_the_waiters_interrupt_safe_signal() {
        // SAFETY: the functions ignore the context.
        static W: BandWaiter =
            unsafe { BandWaiter::new(thread_wake, isr_wake, wait, core::ptr::null_mut()) };
        let flag = portable_atomic_util::Arc::new(portable_atomic::AtomicBool::new(false));
        let ctx = WakeCtx::new(flag.clone(), None);
        ctx.band_waiters
            .store(&W as *const _ as *mut _, Ordering::SeqCst);

        // SAFETY: `ctx` is a live `WakeCtx`, as the executor installs it.
        let woke = unsafe {
            super::nros_rmw_runtime_wake_cb_from_isr(&ctx as *const WakeCtx as *mut c_void)
        };
        assert!(flag.load(Ordering::SeqCst), "the executor's flag is set");
        assert!(
            !woke,
            "no wake object here, so the ISR wake reports it reached none"
        );
        assert_eq!(ISR_WAKES.load(Ordering::SeqCst), 1);
        assert_eq!(
            THREAD_WAKES.load(Ordering::SeqCst),
            0,
            "no thread signal from an ISR"
        );

        // SAFETY: as above.
        unsafe { super::nros_rmw_runtime_wake_cb(&ctx as *const WakeCtx as *mut c_void) };
        assert_eq!(
            THREAD_WAKES.load(Ordering::SeqCst),
            1,
            "the thread path uses `wake`"
        );
        assert_eq!(ISR_WAKES.load(Ordering::SeqCst), 1);
    }

    static ROUTED_THREAD: AtomicUsize = AtomicUsize::new(0);
    static ROUTED_ISR: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn routed_thread(_ctx: *mut c_void) {
        ROUTED_THREAD.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn routed_isr(_ctx: *mut c_void) {
        ROUTED_ISR.fetch_add(1, Ordering::SeqCst);
    }

    /// A device completion from an interrupt: `mark_ready_from_isr` sets the
    /// slot's bit and signals only the band that holds the slot, through its
    /// interrupt-safe wake, never the thread `wake`. A slot no band holds
    /// falls back to the executor's own flag.
    #[test]
    fn an_isr_mark_ready_routes_to_its_band_through_the_interrupt_safe_wake() {
        // SAFETY: the functions ignore the context.
        static W: BandWaiter =
            unsafe { BandWaiter::new(routed_thread, routed_isr, wait, core::ptr::null_mut()) };
        W.slots.store(SlotMask::from_word0(0b0100));
        let flag = portable_atomic_util::Arc::new(portable_atomic::AtomicBool::new(false));
        let ctx = WakeCtx::new(flag.clone(), None);
        ctx.band_waiters
            .store(&W as *const _ as *mut _, Ordering::SeqCst);

        assert!(ctx.mark_ready_from_isr(2), "the band's waiter took it");
        assert!(ctx.ready.test(2), "the bit is set before the wake");
        assert_eq!(ROUTED_ISR.load(Ordering::SeqCst), 1);
        assert_eq!(
            ROUTED_THREAD.load(Ordering::SeqCst),
            0,
            "no thread signal from an ISR"
        );
        assert!(
            !flag.load(Ordering::SeqCst),
            "the executor's own worker sleeps on"
        );

        assert!(
            !ctx.mark_ready_from_isr(5),
            "no band holds slot 5 and there is no wake object"
        );
        assert!(ctx.ready.test(5));
        assert!(
            flag.load(Ordering::SeqCst),
            "the executor's own flag is set"
        );
        assert_eq!(ROUTED_ISR.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_attributed_arrival_wakes_its_band_and_an_unattributed_one_wakes_all() {
        // SAFETY: the contexts are plain indices `wake` decodes.
        static A: BandWaiter = unsafe { BandWaiter::new(wake, wake, wait, core::ptr::null_mut()) };
        static B: BandWaiter =
            unsafe { BandWaiter::new(wake, wake, wait, core::ptr::without_provenance_mut(1)) };
        A.slots.store(SlotMask::from_word0(0b0011));
        B.slots.store(SlotMask::from_word0(0b0100));
        let flag = portable_atomic_util::Arc::new(portable_atomic::AtomicBool::new(false));
        let ctx = WakeCtx::new(flag.clone(), None);
        B.next.store(&A as *const _ as *mut _, Ordering::SeqCst);
        ctx.band_waiters
            .store(&B as *const _ as *mut _, Ordering::SeqCst);

        ctx.mark_ready(2);
        assert_eq!(WOKEN[1].load(Ordering::SeqCst), 1, "slot 2 is B's");
        assert_eq!(WOKEN[0].load(Ordering::SeqCst), 0);
        assert!(
            !flag.load(Ordering::SeqCst),
            "the executor's own worker sleeps on"
        );

        ctx.mark_ready(1);
        assert_eq!(WOKEN[0].load(Ordering::SeqCst), 1, "slot 1 is A's");

        ctx.mark_ready(5);
        assert!(
            flag.load(Ordering::SeqCst),
            "no band holds slot 5: own worker"
        );
        assert_eq!(
            WOKEN[0].load(Ordering::SeqCst) + WOKEN[1].load(Ordering::SeqCst),
            2
        );

        ctx.signal();
        assert_eq!(
            WOKEN[0].load(Ordering::SeqCst),
            2,
            "unattributed: every band"
        );
        assert_eq!(WOKEN[1].load(Ordering::SeqCst), 2);
        assert_eq!(ctx.ready.load(), SlotMask::from_word0(0b100110));
    }

    // Issue 2541.
    /// An entity on a slot past 64 gets an attributed waker: its arrival
    /// marks its own bit (not slot `i % 64`'s or `i % 32`'s) and wakes only
    /// the band worker that holds it. Before, the ready word was one `usize`,
    /// so such a slot got no waker and kept the session-wide wake.
    #[test]
    fn an_arrival_on_a_slot_past_64_marks_its_own_bit_and_wakes_its_band() {
        use super::super::entity_wake;
        const HIGH: usize = 100;
        const {
            assert!(
                HIGH < entity_wake::SLOTS,
                "cfg(test) holds at least 128 slots"
            )
        };
        // SAFETY: the context is a plain index `wake` decodes.
        static H: BandWaiter =
            unsafe { BandWaiter::new(wake, wake, wait, core::ptr::without_provenance_mut(2)) };
        H.slots.store(SlotMask::bit(HIGH));
        let flag = portable_atomic_util::Arc::new(portable_atomic::AtomicBool::new(false));
        let ctx = portable_atomic_util::Arc::new(WakeCtx::new(flag.clone(), None));
        assert_eq!(
            portable_atomic_util::Arc::as_ptr(&ctx) as usize % entity_wake::WAKE_CTX_ALIGN,
            0,
            "the slot rides in the pointer's low bits"
        );
        ctx.band_waiters
            .store(&H as *const _ as *mut _, Ordering::SeqCst);

        assert!(
            entity_wake::waker(&ctx, entity_wake::SLOTS).is_none(),
            "past the capacity there is no attributed waker"
        );
        let waker = entity_wake::waker(&ctx, HIGH).expect("slot 100 is attributed");
        waker.wake_by_ref();
        assert_eq!(ctx.ready.load(), SlotMask::bit(HIGH), "its own bit only");
        assert_eq!(WOKEN[2].load(Ordering::SeqCst), 1, "its band's worker");
        assert!(
            !flag.load(Ordering::SeqCst),
            "the executor's own worker sleeps on"
        );
        assert_eq!(ctx.ready.take(), SlotMask::bit(HIGH));
        drop(waker);
    }
}

/// #5778 -- the number of the next timer or guard condition this process
/// registers. One sequence for both kinds, so a census row id (`timer<n>`,
/// `guard<n>`) and the host profile's label for the same slot agree.
#[cfg(all(
    any(has_rmw, test),
    any(feature = "registration-observer", feature = "profile-mode")
))]
fn next_callback_slot_seq() -> usize {
    static SEQ: portable_atomic::AtomicUsize = portable_atomic::AtomicUsize::new(0);
    SEQ.fetch_add(1, portable_atomic::Ordering::Relaxed)
}
