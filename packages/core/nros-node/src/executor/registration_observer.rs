//! What a REGISTRATION tells a metadata probe about itself.
//!
//! # The fact, and why nothing else can state it
//!
//! A subscription's receive slot is a function of its
//! [`RegistrationPath`][path], and the third axis of that path — *does the
//! backend dispatch this sample in place* — is **half a property of the backend
//! and half a property of the CALL SITE**. The backend half is an image fact
//! (which RMW is linked) and the sizing descriptor already reads it off the
//! `rmw` name. The call-site half is
//! `SubscriptionRequest::in_place_capable`: a delivery shape that must
//! hand its callback more than borrowed bytes cannot use the capability however
//! capable the backend is, and **eleven registration entry points answer it
//! differently**.
//!
//! Before this module the sizing descriptor composed that half from the entry's
//! LANGUAGE, as evidence. Measured against these eleven sites, the evidence is
//! wrong for nine of them: a Rust GENERIC subscription, a `.message_info()` one,
//! a `.safety()` one, a borrowed view, and four of the five C/C++ entry points
//! all buffer, while `registration_path` credited every endpoint of an image on
//! zenoh or XRCE with the in-place row. That over-statement was free while the
//! row was priced at the type's bound; it is an **UNDER-size** the
//! moment the row is priced at what it actually claims, which is nothing
//! (~9 KiB a subscription).
//!
//! So the fact has to come per ENDPOINT. The three candidate sources, and why
//! this is the one:
//!
//! * the **contract** cannot state it — `system.contract.yaml` says what an
//!   image KEEPS, and which of eleven overloads its code calls is a property of
//!   the code, not of a declaration;
//! * a **second opinion** derived in the CLI — "what would a Rust entry do" —
//!   is what is already there and already wrong;
//! * the **probe** runs the code. A metadata-mode build registers its
//!   subscriptions for real against a recording backend, so the one site that
//!   knows the answer can simply say it.
//!
//! # One site, because there is only one
//!
//! Twelve hand-rolled registration prologues were collapsed into
//! `Executor::open_subscription`, which is *"the only place in this
//! crate that `Subscription::supports_process_in_place` is read"*. That is also
//! the only place where the call site's own answer and the topic it registers
//! are both in scope, so it is where the observation belongs — every language
//! surface reaches it, and a twelfth entry point cannot be added without
//! passing through it.
//!
//! What travels is the CALL SITE's half alone, never the conjunction the
//! executor computed. A probe links the RECORDING backend, whose in-place
//! answer is its own and not the shipped one's, so reporting
//! `SubscriptionOpen::in_place` would describe the probe rather than the image.
//! The consumer composes the two halves itself.
//!
//! # Not compiled unless a probe asks for it
//!
//! Behind `registration-observer`, which `nros`'s `metadata-mode` turns on.
//! Every generated host image carries it, because the image is its own census
//! producer, so having the feature does not make a process a census run:
//! [`recording_run`] says whether this one is.
//!
//! [path]: https://docs.rs/nros-sizing-descriptor

// GitHub #7825; the image as its own census producer is issue 1419.

use core::sync::atomic::{AtomicBool, Ordering};
use nros_rmw::sync::Mutex;

// GitHub #7825.
static RECORDING_RUN: AtomicBool = AtomicBool::new(false);

/// Mark this process as a recording run: a census run, or the metadata probe.
/// Set once, before anything is registered, by whatever arms the recorder
/// (`nros_metadata::metadata_mode::listen_for_registrations`, the probe
/// harness). Never cleared in a real process.
pub fn mark_recording_run() {
    RECORDING_RUN.store(true, Ordering::Release);
}

/// Is this process a recording run (a census run or the metadata probe)?
///
/// The question a code path that behaves differently for the recorder must
/// ask, instead of whether the feature is compiled in: a production run of a
/// generated host image has the feature and must behave as any other image.
#[must_use]
pub fn recording_run() -> bool {
    RECORDING_RUN.load(Ordering::Acquire)
}

/// Test support: make this process a production run again.
#[doc(hidden)]
pub fn clear_recording_run_for_test() {
    RECORDING_RUN.store(false, Ordering::Release);
}

/// What one registration reports about itself.
///
/// A struct rather than a bare `bool` because the reason a shape cannot
/// dispatch in place is worth nothing to a consumer, while the topic it
/// registered is the only key the recorder can attribute it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedRegistration<'a> {
    /// The topic name as the registration RESOLVED it — the same string the
    /// backend was handed.
    pub topic: &'a str,
    /// The message type name.
    pub type_name: &'a str,
    /// Can THIS delivery shape dispatch out of the backend's own receive slot?
    ///
    /// The call site's half of the in-place question, verbatim from
    /// `SubscriptionRequest::in_place_capable` (private: the prologue's argument
    /// is an implementation detail of this crate, and the FACT is what crosses).
    /// NOT conjoined with the backend's answer — see the module docs.
    pub in_place_capable: bool,
    /// Did this registration claim the CLOSURE buffer (`RX_BUF`)
    /// for its receive slot, rather than a bound it stated?
    ///
    /// The buffered half of the registration path, observed the way
    /// [`Self::in_place_capable`] is: the funnel holds the slot size it is
    /// about to claim (`SubscriptionRequest::slot_bytes`), so it knows which
    /// buffered row it took -- `unbounded` (the closure buffer; a Rust generic
    /// or a type-erased registration, a C/C++ site that stated no hint) or
    /// `typed_bound` (a size the call site derived from its type). The
    /// sizing descriptor used to infer this from the entry's LANGUAGE, which
    /// a survey of registration sites shows is a proxy: a C/C++ site with no hint takes
    /// `RX_BUF` exactly like the Rust generic one.
    pub claims_closure_buffer: bool,
}

/// A sink a metadata probe installs to hear every subscription registration.
pub type RegistrationObserver = fn(ObservedRegistration<'_>);

static OBSERVER: Mutex<Option<RegistrationObserver>> = Mutex::new(None);

/// Install the sink. Idempotent; the last caller wins.
///
/// Called once by `nros::metadata_mode` before the component's `configure()`
/// runs. Nothing else may call it: two observers would be two answers about one
/// registration, which is the drift this module exists to remove.
pub fn set_observer(observer: RegistrationObserver) {
    OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the sink — for a probe that resets its recorder between components.
pub fn clear_observer() {
    OBSERVER.with(|slot| *slot = None);
}

/// Report one registration. A no-op when nothing is listening, which is every
/// build that is not a probe.
///
/// Gated exactly as `super::spin` is, which is the only caller: with no RMW seam
/// compiled in there is no registration to report, and an ungated definition
/// would be dead code in precisely the configuration that proves it unused.
#[cfg(any(has_rmw, test))]
pub(crate) fn observe(reg: ObservedRegistration<'_>) {
    // The lock is released before the sink runs: the sink records into the
    // probe's own recorder, which may itself register nothing but is not this
    // module's to reason about, and holding a global across a callback is how a
    // single-threaded probe still manages to deadlock itself.
    let sink = OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

/// A node whose own code registered a
/// lifecycle state machine.
///
/// "The code decides which nodes are managed, as in ROS 2" (ruled
/// 2026-11-13), and the build learns it the way it learns `in_place`: the
/// probe runs the code, and the one funnel every lifecycle registration passes
/// through (`register_lifecycle_services_named`) says so. No source is
/// scanned and no component declares the fact by hand.
///
/// The node is named as the executor's node table holds it -- the same final
/// name and namespace `managed_node_id` matches on -- so the recorder joins it
/// onto the node row it recorded for that node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedLifecycle<'a> {
    /// The node's final name.
    pub name: &'a str,
    /// The node's namespace, as the node table holds it (`""`, `/` or `/ns`).
    pub namespace: &'a str,
}

/// A sink a metadata probe installs to hear every lifecycle registration.
pub type LifecycleObserver = fn(ObservedLifecycle<'_>);

static LIFECYCLE_OBSERVER: Mutex<Option<LifecycleObserver>> = Mutex::new(None);

/// Install the lifecycle sink. Same contract as [`set_observer`]: only
/// `nros::metadata_mode` calls it, and the last caller wins.
pub fn set_lifecycle_observer(observer: LifecycleObserver) {
    LIFECYCLE_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the lifecycle sink.
pub fn clear_lifecycle_observer() {
    LIFECYCLE_OBSERVER.with(|slot| *slot = None);
}

/// Report one lifecycle registration. A no-op when nothing is listening.
///
/// Called only AFTER the machine and its servers exist, so a refused
/// registration (a second machine on one node, a full table) reports nothing:
/// a node the sidecar calls managed must be one the image really manages.
#[cfg(any(all(has_rmw, feature = "lifecycle-services"), test))]
pub(crate) fn observe_lifecycle(reg: ObservedLifecycle<'_>) {
    // Released before the sink runs, as in `observe`.
    let sink = LIFECYCLE_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

// Issue 2681.
/// A node created through the executor's own builder.
///
/// The census counts a node when `nros::census_hooks::on_node_create` opens it
/// in the recorder, and the C, C++ and declarative Rust routes call that hook.
/// The imperative Rust routes -- `Executor::node_builder(..).build()`,
/// `Executor::create_node` and the `create_node_on*` forms, all of which build
/// through `NodeBuilder::build` -- live in this crate, below `nros`, so they
/// could not call it, and a census of an image built that way recorded no row
/// for its nodes. `build` reports here instead. Reopening a node is idempotent
/// in the recorder, so the declarative route, which builds through
/// the same builder and then calls the hook, still records once.
///
/// The node is named as the node table will hold it: the final name and
/// namespace the builder resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedNodeCreate<'a> {
    /// The node's final name.
    pub name: &'a str,
    /// The node's namespace, as the node table holds it.
    pub namespace: &'a str,
}

/// A sink a metadata probe installs to hear every node the builder creates.
pub type NodeCreateObserver = fn(ObservedNodeCreate<'_>);

static NODE_CREATE_OBSERVER: Mutex<Option<NodeCreateObserver>> = Mutex::new(None);

/// Install the node-creation sink. Same contract as [`set_observer`]: only
/// `nros::metadata_mode` calls it, and the last caller wins.
pub fn set_node_create_observer(observer: NodeCreateObserver) {
    NODE_CREATE_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the node-creation sink.
pub fn clear_node_create_observer() {
    NODE_CREATE_OBSERVER.with(|slot| *slot = None);
}

/// Report one node creation. A no-op when nothing is listening.
///
/// Called BEFORE the node table answers, like `observe_parameter_declare`: a
/// node the full table refuses is exactly the one the census must count.
///
/// Gated like [`observe`]: its only caller is the node builder, which exists
/// only with an RMW seam.
#[cfg(any(has_rmw, test))]
pub(crate) fn observe_node_create(reg: ObservedNodeCreate<'_>) {
    // Released before the sink runs, as in `observe`.
    let sink = NODE_CREATE_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

// Issue 2985.
/// Which kind of executor callback slot the Rust code created, as the census
/// tells them apart (`nros::node_metadata::TimerKind`, which this crate sits
/// below).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackSlotKind {
    /// A repeating timer on the steady clock.
    Wall,
    /// A repeating timer on a chosen clock.
    Clock,
    /// A timer that fires once.
    Oneshot,
    /// A repeating timer in a named callback group.
    InGroup,
    /// A guard condition: one slot, no period.
    GuardCondition,
    // GitHub #7600.
    /// A device event source: one guard-shaped slot, no period. Its row id
    /// (`device<seq>`) comes from a sequence of its own, so device ids do not
    /// move when a timer is added.
    Device,
}

// #5778 -- the slot writers report here; the per-route hooks are gone. GitHub
// #7600 added the device writer.
/// One timer, guard condition or device event source the executor is about to
/// take a callback slot for.
///
/// Timers and guard conditions never reach the RMW, so the census counts them
/// only when something reports them. The two executor primitives that write a
/// timer or a guard-condition slot -- `register_timer_entry_with` and
/// `register_guard_condition_on` -- report here, and nothing else does:
/// every route reaches one of them (the C and C++ shims, the
/// declarative sink, the Rust `Node` methods and a Rust caller of the public
/// `Executor::register_*` forms), so each slot is counted once, in one place.
/// Before, each route recorded at its own call site, and a Rust caller of the
/// public primitive was counted by none: an `ExecutorFull` at boot on an image
/// sized from that census.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedCallbackSlot {
    /// The kind of slot.
    pub kind: CallbackSlotKind,
    /// A timer's period in milliseconds, as the code passed it; `None` for a
    /// guard condition or a device.
    pub period_ms: Option<u64>,
    /// This slot's number among every timer and guard condition the process
    /// registered, or for a device among every device. The census names the
    /// row from it (`timer<seq>` / `guard<seq>` / `device<seq>`) and the host
    /// profile labels its row the same way, so the two join.
    pub seq: usize,
}

impl CallbackSlotKind {
    /// The kind of a timer, from what its primitive was handed: a one-shot
    /// first, then a named group, then the clock.
    pub fn of_timer(source: super::TimerClockSource, oneshot: bool, group: Option<&str>) -> Self {
        if oneshot {
            Self::Oneshot
        } else if group.is_some() {
            Self::InGroup
        } else if matches!(source, super::TimerClockSource::Steady) {
            Self::Wall
        } else {
            Self::Clock
        }
    }
}

/// A sink a metadata probe installs to hear every imperative Rust timer and
/// guard condition.
pub type CallbackSlotObserver = fn(ObservedCallbackSlot);

static CALLBACK_SLOT_OBSERVER: Mutex<Option<CallbackSlotObserver>> = Mutex::new(None);

/// Install the callback-slot sink. Same contract as [`set_observer`]: only
/// `nros::metadata_mode` calls it, and the last caller wins.
pub fn set_callback_slot_observer(observer: CallbackSlotObserver) {
    CALLBACK_SLOT_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the callback-slot sink.
pub fn clear_callback_slot_observer() {
    CALLBACK_SLOT_OBSERVER.with(|slot| *slot = None);
}

/// Report one imperative timer or guard condition. A no-op when nothing is
/// listening.
///
/// Called BEFORE the executor answers, like `observe_node_create`: a slot the
/// full callback table refuses is exactly the one the census must count.
///
/// Its only callers are the two slot primitives, which exist only with an RMW
/// seam.
#[cfg(any(has_rmw, test))]
pub(crate) fn observe_callback_slot(reg: ObservedCallbackSlot) {
    // Released before the sink runs, as in `observe`.
    let sink = CALLBACK_SLOT_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

// GitHub #6693 (RFC-0150 S2).
/// The callback that one group observation is about: the two kinds of
/// callback a registration can place in a named group.
///
/// Every other kind of callback (a service, a client, an action, a guard
/// condition) registers with no group, so it is in its node's default group
/// by construction and is not observed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupedCallback<'a> {
    /// A subscription, named as [`ObservedRegistration`] names it.
    Subscription {
        /// The topic name as the registration resolved it.
        topic: &'a str,
        /// The message type name.
        type_name: &'a str,
    },
    /// A timer, by its slot sequence ([`ObservedCallbackSlot::seq`]).
    Timer {
        /// The slot's number among every timer and guard condition.
        seq: usize,
    },
}

/// Which callback group the executor placed one callback in.
///
/// Reported by the registration itself, after the executor recorded the
/// group, so it states what the image does, not what the code meant: the
/// node is the one whose group table the executor used, which for a C
/// timer is the executor's primary node, because the C timer carries none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedGroupMembership<'a> {
    /// The node's final name.
    pub name: &'a str,
    /// The node's namespace, as the node table holds it.
    pub namespace: &'a str,
    /// The callback.
    pub callback: GroupedCallback<'a>,
    /// The group, or `None` for the node's default group.
    pub group: Option<&'a str>,
}

/// A sink a metadata probe installs to hear every group placement.
pub type GroupObserver = fn(ObservedGroupMembership<'_>);

static GROUP_OBSERVER: Mutex<Option<GroupObserver>> = Mutex::new(None);

/// Install the group sink. Same contract as [`set_observer`]: only
/// `nros::metadata_mode` calls it, and the last caller wins.
pub fn set_group_observer(observer: GroupObserver) {
    GROUP_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the group sink.
pub fn clear_group_observer() {
    GROUP_OBSERVER.with(|slot| *slot = None);
}

/// Report one group placement. A no-op when nothing is listening.
///
/// Called only after the registration succeeded: a callback the sidecar
/// places in a group is one the image really registered there.
#[cfg(any(has_rmw, test))]
pub(crate) fn observe_group(reg: ObservedGroupMembership<'_>) {
    // Released before the sink runs, as in `observe`.
    let sink = GROUP_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

/// The longest topic or type name a pending callback keeps. A longer one is
/// not noted, so its placement is not observed, and the consumer refuses it
/// as unobserved rather than matching it on a truncated name.
#[cfg(all(feature = "registration-observer", any(has_rmw, test)))]
const PENDING_NAME_BYTES: usize = 256;

/// A callback the executor has taken a slot for and has not yet placed in a
/// group, owned so it outlives the borrow its registration was handed.
#[cfg(all(feature = "registration-observer", any(has_rmw, test)))]
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "one value, in one static, compiled only into a metadata probe"
)]
pub(crate) enum PendingCallback {
    /// A subscription.
    Subscription {
        topic: heapless::String<PENDING_NAME_BYTES>,
        type_name: heapless::String<PENDING_NAME_BYTES>,
    },
    /// A timer.
    Timer { seq: usize },
}

#[cfg(all(feature = "registration-observer", any(has_rmw, test)))]
impl PendingCallback {
    /// The borrowed form an observation carries.
    pub(crate) fn as_grouped(&self) -> GroupedCallback<'_> {
        match self {
            Self::Subscription { topic, type_name } => GroupedCallback::Subscription {
                topic: topic.as_str(),
                type_name: type_name.as_str(),
            },
            Self::Timer { seq } => GroupedCallback::Timer { seq: *seq },
        }
    }
}

// The registration that knows a callback's name (the subscription prologue,
// the timer primitive) is not the one that places it in a group (the group
// funnel, which every registration calls with only its slot). The first notes
// the callback here, keyed by slot; the funnel takes it. Registration runs on
// one thread, so the note the funnel takes is the one its own registration
// left; a registration that failed between the two leaves a note the next one
// overwrites.
#[cfg(all(feature = "registration-observer", any(has_rmw, test)))]
static PENDING: Mutex<Option<(usize, PendingCallback)>> = Mutex::new(None);

/// Note the callback that is about to occupy `slot`.
#[cfg(all(feature = "registration-observer", any(has_rmw, test)))]
pub(crate) fn note_pending(slot: usize, callback: GroupedCallback<'_>) {
    let pending = match callback {
        GroupedCallback::Subscription { topic, type_name } => {
            match (
                heapless::String::try_from(topic),
                heapless::String::try_from(type_name),
            ) {
                (Ok(topic), Ok(type_name)) => {
                    Some(PendingCallback::Subscription { topic, type_name })
                }
                _ => None,
            }
        }
        GroupedCallback::Timer { seq } => Some(PendingCallback::Timer { seq }),
    };
    PENDING.with(|p| *p = pending.map(|c| (slot, c)));
}

/// Take the callback noted for `slot`, if the last note was for it.
#[cfg(all(feature = "registration-observer", any(has_rmw, test)))]
pub(crate) fn take_pending(slot: usize) -> Option<PendingCallback> {
    PENDING.with(|p| match p.take() {
        Some((s, c)) if s == slot => Some(c),
        _ => None,
    })
}

// Issue 2670.
/// A parameter that Rust code declared through one of the executor's own
/// declaration routes.
///
/// The census learns which parameters a node declares from
/// `nros::census_hooks::on_param_declare`, which the C, C++ and declarative
/// Rust routes call. The four imperative Rust routes live in this crate --
/// `Node::declare_parameter::<T>`, `Node::declare_parameter_with_descriptor`,
/// and the deprecated `Executor::declare_parameter` /
/// `Executor::declare_parameter_with_descriptor` -- and this crate sits below
/// `nros`, so they cannot call that hook. Before this observer they reported
/// nothing, so a contract that omitted one of their parameters sized the store
/// short and the census raised no `param-missing-in-contract`.
///
/// Only those four routes report here. The `_on` forms they forward to are
/// also what the C and C++ shims and the declarative route call, and those
/// already record through `on_param_declare`; observing there would record
/// each of their parameters twice.
///
/// The node is named as the executor's node table holds it, because a
/// declaration names its node by id, not by the census's current-node cursor.
#[cfg(feature = "param-store")]
#[derive(Debug, Clone, Copy)]
pub struct ObservedParameterDeclare<'a> {
    /// The declaring node's final name.
    pub node_name: &'a str,
    /// The declaring node's namespace, as the node table holds it.
    pub node_namespace: &'a str,
    /// The parameter name.
    pub name: &'a str,
    /// The value the code passed. `None` for the typed builder, which is
    /// observed when it is created, before any `.default(..)` is attached.
    pub value: Option<&'a nros_params::ParameterValue>,
    /// The declared type. For a `value`, its own type.
    pub parameter_type: nros_params::ParameterType,
}

/// A sink a metadata probe installs to hear every imperative Rust parameter
/// declaration.
#[cfg(feature = "param-store")]
pub type ParameterDeclareObserver = fn(ObservedParameterDeclare<'_>);

#[cfg(feature = "param-store")]
static PARAMETER_DECLARE_OBSERVER: Mutex<Option<ParameterDeclareObserver>> = Mutex::new(None);

/// Install the parameter-declaration sink. Same contract as [`set_observer`]:
/// only `nros::metadata_mode` calls it, and the last caller wins.
#[cfg(feature = "param-store")]
pub fn set_parameter_declare_observer(observer: ParameterDeclareObserver) {
    PARAMETER_DECLARE_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the parameter-declaration sink.
#[cfg(feature = "param-store")]
pub fn clear_parameter_declare_observer() {
    PARAMETER_DECLARE_OBSERVER.with(|slot| *slot = None);
}

/// Report one imperative declaration. A no-op when nothing is listening.
///
/// Called BEFORE the store answers, like `on_param_declare`: a declaration
/// the store refuses for being full is exactly the one the census must see.
///
/// Gated like [`observe`]: its only caller is the executor, which exists only
/// with an RMW seam.
#[cfg(all(feature = "param-store", any(has_rmw, test)))]
pub(crate) fn observe_parameter_declare(reg: ObservedParameterDeclare<'_>) {
    // Released before the sink runs, as in `observe`.
    let sink = PARAMETER_DECLARE_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

// Issue 2964.
/// A node that opted into undeclared parameters: a remote set may create a
/// name its code never declared (`allow_undeclared_parameters(true)`), or
/// its code reads and writes names through `use_undeclared_parameters`.
///
/// A metadata probe that hears this can no longer say what the node
/// declares: its store holds whatever a peer or the code writes later, so the
/// recorded declarations are a floor and never a count. The probe marks its
/// record incomplete, and the build keeps the default store for that image.
#[cfg(feature = "param-store")]
#[derive(Debug, Clone, Copy)]
pub struct ObservedUndeclaredParameters<'a> {
    /// The node's final name.
    pub node_name: &'a str,
    /// The node's namespace, as the node table holds it.
    pub node_namespace: &'a str,
}

/// A sink a metadata probe installs to hear a node opt into undeclared
/// parameters.
#[cfg(feature = "param-store")]
pub type UndeclaredParametersObserver = fn(ObservedUndeclaredParameters<'_>);

#[cfg(feature = "param-store")]
static UNDECLARED_PARAMETERS_OBSERVER: Mutex<Option<UndeclaredParametersObserver>> =
    Mutex::new(None);

/// Install the undeclared-parameters sink. Same contract as [`set_observer`]:
/// only `nros::metadata_mode` calls it, and the last caller wins.
#[cfg(feature = "param-store")]
pub fn set_undeclared_parameters_observer(observer: UndeclaredParametersObserver) {
    UNDECLARED_PARAMETERS_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the undeclared-parameters sink.
#[cfg(feature = "param-store")]
pub fn clear_undeclared_parameters_observer() {
    UNDECLARED_PARAMETERS_OBSERVER.with(|slot| *slot = None);
}

/// Report that a node opted into undeclared parameters. A no-op when nothing
/// is listening.
#[cfg(all(feature = "param-store", any(has_rmw, test)))]
pub(crate) fn observe_undeclared_parameters(reg: ObservedUndeclaredParameters<'_>) {
    // Released before the sink runs, as in `observe`.
    let sink = UNDECLARED_PARAMETERS_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(reg);
    }
}

// GitHub #6713 -- the executor's pass facts, from the code that sets them.
/// A setting the code gave an executor that decides whether an arrival can
/// wait one more pass of its level: the response-time analysis needs it,
/// and only the code knows it.
///
/// The build learns it the way it learns `in_place`: the probe runs the code,
/// and the executor's own constructor and setters say what they were given.
/// No source is scanned for calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservedExecutorSetting {
    /// An executor was opened, with the standard semantics and the any-trigger.
    Opened,
    /// Its semantics were set; `true` for logical execution time.
    Semantics { logical_execution_time: bool },
    /// Its trigger was set; `true` for the any-trigger (the default), `false`
    /// for one that can hold a ready callback back.
    Trigger { any: bool },
    // GitHub #7140.
    /// A wake source was registered on it: a next-deadline function the
    /// executor calls on every pass, under its lock.
    WakeSource,
}

/// A sink a metadata probe installs to hear every executor setting.
pub type ExecutorSettingObserver = fn(ObservedExecutorSetting);

static EXECUTOR_SETTING_OBSERVER: Mutex<Option<ExecutorSettingObserver>> = Mutex::new(None);

/// Install the executor-setting sink. Same contract as [`set_observer`]: only
/// `nros::metadata_mode` calls it, and the last caller wins.
pub fn set_executor_setting_observer(observer: ExecutorSettingObserver) {
    EXECUTOR_SETTING_OBSERVER.with(|slot| *slot = Some(observer));
}

/// Remove the executor-setting sink.
pub fn clear_executor_setting_observer() {
    EXECUTOR_SETTING_OBSERVER.with(|slot| *slot = None);
}

/// Report one executor setting. A no-op when nothing is listening. Its only
/// callers are the executor's setters, compiled with an RMW.
#[cfg(any(has_rmw, test))]
pub(crate) fn observe_executor_setting(setting: ObservedExecutorSetting) {
    // Released before the sink runs, as in `observe`.
    let sink = EXECUTOR_SETTING_OBSERVER.with(|slot| *slot);
    if let Some(sink) = sink {
        sink(setting);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observing_an_executor_setting_with_no_sink_is_a_no_op() {
        clear_executor_setting_observer();
        observe_executor_setting(ObservedExecutorSetting::Opened);
    }

    #[test]
    fn observing_a_lifecycle_registration_with_no_sink_is_a_no_op() {
        clear_lifecycle_observer();
        observe_lifecycle(ObservedLifecycle {
            name: "talker",
            namespace: "/",
        });
    }

    /// The unlistened path is what every shipped image compiles, so it is the
    /// one that must not panic or block.
    #[test]
    fn observing_with_no_sink_is_a_no_op() {
        clear_observer();
        observe(ObservedRegistration {
            topic: "/chatter",
            type_name: "std_msgs/msg/String",
            in_place_capable: true,
            claims_closure_buffer: false,
        });
    }
}
