//! Node abstraction for nros
//!
//! This crate provides the high-level Node API for creating ROS 2 compatible
//! publishers and subscribers on embedded systems.
//!
//! # Executor-Based API
//!
//! The executor-based API provides a unified interface that works on both
//! std (desktop) and no_std (embedded) targets.
//!
//! ## Desktop Example
//!
//! ```ignore
//! use nros::prelude::*;
//! use std_msgs::msg::Int32;
//!
//! let config = ExecutorConfig::from_env().node_name("my_node");
//! let mut executor: Executor = Executor::open(&config)?;
//!
//! // Register subscription callback
//! let node = executor.node_builder("my_node").build()?;
//! executor.node_mut(node).create_subscription::<Int32, _>("/topic", |msg: &Int32| {
//!     println!("Received: {}", msg.data);
//! })?;
//!
//! // Spin (processes callbacks)
//! executor.spin(SpinOptions::default());
//! ```
//!
//! ## Embedded Example
//!
//! ```ignore
//! use nros::prelude::*;
//! use std_msgs::msg::Int32;
//!
//! let config = ExecutorConfig { locator: "tcp/192.168.1.1:7447", ..Default::default() };
//! let mut executor: Executor = Executor::open(&config)?;
//!
//! // Register subscription callback
//! let node = executor.node_builder("my_node").build()?;
//! executor.node_mut(node).create_subscription::<Int32, _>("/cmd", |msg: &Int32| {
//!     // process message...
//! })?;
//!
//! // In your main loop:
//! loop {
//!     executor.spin_once(core::time::Duration::from_millis(10));
//!     // platform delay...
//! }
//! ```
//!
//! # Features
//!
//! - `alloc` - Enable heap allocation (the parameter store's heap fallback, argv parameter overrides)

#![no_std]

// phase-359 W10 — force the POSIX platform port into the UNIT-TEST link.
//
// `nros-platform-cffi` (with `posix-c-port`) is a host dev-dependency, but a
// dev-dep is only LINKED if something references the crate, and nothing in this
// crate's `src/` does — it reaches the platform through bare `extern "C"`
// declarations. So the C objects were never pulled in and every
// `nros_platform_*` symbol was undefined at test-link time, which is why
// `open_threaded`'s tests could not be run against a platform task until now.
// Issue 0612 records the same shape for `tests/signal_fd_wake.rs`, which this
// does NOT fix: that is a separate integration binary with its own link.
#[cfg(test)]
extern crate nros_platform_cffi as _;

// Phase 248 (C2) — `nros-rmw-cyclonedds[-sys]` deps removed (issue 0060,
// Tier 1). Per-type descriptor registration is now the generic
// `nros_rmw::register_type_descriptor` seam (see `rmw_type_registry`);
// the Cyclone backend installs its registrar from its own crate. The
// `needs-type-descriptors` capability feature (no dep edge) still emits
// `cfg(rmw_needs_type_descriptors)` to compile the schema-passing body +
// `M: Message` bound for builds where a descriptor-needing backend is
// linked by the umbrella.

// phase-359 W10 — no `std` feature. A test build is a hosted harness, so
// `std` exists there whatever the features say; nothing else gets it.
#[cfg(test)]
extern crate std;

#[cfg(feature = "alloc")]
extern crate alloc;

// Issue 3068 — the one capture sink this crate's tests log into.
#[cfg(test)]
mod test_log_capture;

/// The wire framing of action messages: one spelling of every payload offset.
pub mod action_frame;
/// The boot self-report, for boards with no reachable log sink.
pub mod boot_report;
pub mod c_waker;
pub mod config;
/// The endpoint inventory the contract declares, per node instance: the
/// table registrations will be held to.
pub mod declared_inventory;
/// The DECLARED QoS history depth, and the registration check
/// over it. Rust's half of what C++ does with `NROS_SUBSCRIBE`'s
/// `static_assert` and C with `NROS_ASSERT_DECLARED_DEPTH`.
pub mod declared_qos;
/// What the process environment overrode (node identity, session mode),
/// applied where the statement lives.
pub mod env_override;
/// The compile-time message-format check.
///
/// Gated exactly like [`session`], whose `IMAGE_SERIALIZATION_FORMAT_ID` it
/// compares against: with no RMW seam compiled in there is no backend, so
/// there is no format for a message to disagree with.
#[cfg(any(has_rmw, test))]
pub mod format_check;
/// Runtime cyclonedds type-descriptor registry hook.
pub mod rmw_type_registry;

pub mod executor;
pub mod lifecycle;
pub mod limits;
pub mod names;
// GitHub #7325 -- topics received as E2E companion frames. The table is always
// present, so a contract's generated code can name it and refuse at compile
// time (`companion::ENABLED`) rather than fail to resolve a path.
pub mod companion;
// GitHub #7573.
mod node;
mod node_options;
mod primitive_options;
mod publisher;
pub mod qos_deadline;
pub mod ros_args;
#[cfg(any(has_rmw, test))]
pub mod session;
// RFC-0038 D5.
pub mod slot_pool;
mod subscriber;
/// The `/clock` time source. Feature-gated: an image that will
/// never see a simulator should not carry the subscription or the message crate.
/// Also gated on `has_rmw`, like `session` and the entity API it uses: without a
/// backend there is no subscription to install, so the module would be a
/// conversion helper with no caller.
#[cfg(all(feature = "sim-time", any(has_rmw, test)))]
pub mod time_source;
pub mod timer;

// MockSession only matters when neither a real RMW backend feature
// nor lifecycle-services is enabled — the same gate as
// `session::ConcreteSession = MockSession` and the executor tests in
// `executor/mod.rs:42`. Compiling mock.rs unconditionally under
// `cfg(test)` produced "never constructed / never used" warnings on
// `cargo build --tests` when feature-unification activated a real
// RMW backend (e.g. workspace builds with `rmw-uorb` on).
#[cfg(all(test, not(feature = "rmw-cffi")))]
pub(crate) mod mock;

// Issue 0092 — the service servers these modules build (`executor::
// EmbeddedServiceServer`) only exist when an RMW backend is present
// (`#[cfg(any(has_rmw, test))]` on `executor::handles`). Gate the modules on
// `has_rmw` too — `--features {lifecycle,param}-services` with no RMW otherwise
// fails to resolve `EmbeddedServiceServer`. Service servers are meaningless
// without a backend; every shipping app/entry selects an RMW (→ has_rmw). The
// `test` arm keeps the modules in test builds.
#[cfg(all(feature = "param-services", any(has_rmw, test)))]
pub mod parameter_services;

// Issue 1897 -- the parameter STORE's executor state, on its own feature.
// `param-services` implies `param-store`, and the six servers' module above
// builds on this one; a `param-store` image compiles none of them.
#[cfg(all(feature = "param-store", any(has_rmw, test)))]
pub(crate) mod param_store;

// Issue 1468 — the parameter family's message GEOMETRY, which BOTH service
// families are sized from, so its gate is the DISJUNCTION of theirs.
//
// `lifecycle_services` reads three numbers out of here (the inbox slot, the
// depth, the service-set bound) and phase-461 W2 read them out of
// `parameter_services` instead, across the gate above. The numbers were right;
// the module holding them was behind a feature the reader does not select, so
// `--features lifecycle-services` without `param-services` did not compile.
//
// Separating them is the fix and the honest shape: the SERVICES need the
// `rcl_interfaces` message crate `param-services` brings, the GEOMETRY is
// arithmetic over `config`'s declared shapes and `nros_params`' resolved
// capacities and needs nothing. Only the first is a capability a consumer
// picks. `any(has_rmw, test)` is carried over unchanged from both module
// gates, so no image compiles this that did not compile it before.
#[cfg(all(
    any(feature = "param-store", feature = "lifecycle-services"),
    any(has_rmw, test)
))]
pub mod param_sizing;

/// phase-303 W4 (#0267) — construct the outbound CDR writer. Every tx path routes
/// through here so the wire encoding is chosen in ONE place.
///
/// **DEFAULT XCDR1 — corrected 2026-07-26 after live verification.** An earlier
/// version selected XCDR2 (DELIMITED_CDR2) for iron/jazzy+. That is WRONG: a
/// default Jazzy peer serializes its types FINAL/XCDR1 on the wire (verified
/// live + by `nros_serdes::cdr::tests::xcdr1_header_matches_live_jazzy_wire_bytes`),
/// and an APPENDABLE/XCDR2 writer is DDS-incompatible with its FINAL readers. So
/// nano-ros emits XCDR1 — byte-identical to a default Jazzy node. The XCDR2 path
/// (`new_with_header_xcdr2` + the generated DHEADER wrap) stays built for a
/// future PER-TYPE `@appendable` opt-in, not an edition blanket. See #0267.
#[inline]
pub(crate) fn tx_writer(buf: &mut [u8]) -> Result<nros_core::CdrWriter<'_>, nros_core::SerError> {
    nros_core::CdrWriter::new_with_header(buf)
}

// GitHub #6840 -- tests that treat a result as opaque bytes hand the core a
// valid `GetResult_Response` for a result whose first member is 4-aligned:
// `[header][status][pad to 4][bytes]`, so the result starts at reply byte 8.
#[cfg(test)]
#[allow(
    dead_code,
    reason = "used by the executor tests, which some feature sets compile out"
)]
pub(crate) fn test_response(result: &[u8]) -> heapless::Vec<u8, 512> {
    let mut v = heapless::Vec::new();
    v.extend_from_slice(&[0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0])
        .unwrap();
    v.extend_from_slice(result).unwrap();
    v
}

// GitHub #6839 -- the unknown-goal reply of a raw server in a test: an empty
// result, in the same opaque shape as `test_response`.
#[cfg(test)]
#[allow(
    dead_code,
    reason = "used by the executor tests, which some feature sets compile out"
)]
pub(crate) fn test_default_response(
    _context: *mut core::ffi::c_void,
    buf: &mut [u8],
) -> Result<usize, executor::NodeError> {
    let r = test_response(&[]);
    let out = buf
        .get_mut(..r.len())
        .ok_or(executor::NodeError::BufferTooSmall)?;
    out.copy_from_slice(&r);
    Ok(r.len())
}

// GitHub #6840.
/// Serialize a `GetResult_Response` holding `result` into `buf`, with this
/// image's encapsulation header (`tx_writer`), the status a placeholder the
/// action server sets on each reply. Returns its length.
pub fn encode_get_result_response<R: nros_core::Serialize>(
    buf: &mut [u8],
    result: &R,
) -> Result<usize, nros_core::SerError> {
    let mut writer = tx_writer(buf)?;
    nros_core::encode_get_result_response(&mut writer, 0, result)?;
    Ok(writer.position())
}

// Re-export parameter types when param-services is enabled.
//
// phase-417 W4.a — `ParameterRange` and the on-set-hook vocabulary join the
// list for the reason the list exists: `nros-c` and `nros-cpp` depend on
// `nros-node` and not on `nros-params`, so a type they cannot name here is a
// capability their surface cannot expose, whatever the store does.
/// Deprecated: the store answers `Result<(), ParameterError>`.
#[cfg(feature = "param-store")]
#[allow(deprecated)]
pub use nros_params::SetParameterResult;
#[cfg(feature = "param-store")]
pub use nros_params::{
    NodeKey as ParameterNodeKey, OnSetContext, OnSetParameterFn, OnSetParameterHandle,
    ParameterDescriptor, ParameterError, ParameterRange, ParameterServer, ParameterType,
    ParameterValue,
};
// Why a launch parameter's baked text has no value to seed; `nros-cpp`'s
// launch seed answers each case.
#[cfg(feature = "param-store")]
pub use nros_params::LaunchTextError;
// phase-491 — the bounds a C caller's buffers are sized against (RFC-0105 D10).
#[cfg(feature = "param-store")]
pub use nros_params::{
    MAX_ARRAY_LEN, MAX_BYTE_ARRAY_LEN, MAX_PARAM_NAME_LEN, MAX_STRING_ARRAY_LEN,
    MAX_STRING_VALUE_LEN,
};

#[cfg(all(feature = "lifecycle-services", any(has_rmw, test)))]
pub mod lifecycle_services;

/// Ledger row `c:logging_rosout_enabled` — the `/rosout`
/// publisher half. `has_rmw` for the same reason `lifecycle_services` has it:
/// the module names `EmbeddedPublisher`, which does not exist without a
/// backend.
#[cfg(all(feature = "rosout", any(has_rmw, test)))]
pub mod rosout;

// Export standalone node (without transport)
pub use node::{Node as StandaloneNode, NodeConfig, NodeError as StandaloneNodeError};

pub use publisher::PublisherHandle;
pub use subscriber::SubscriptionHandle;

// Re-export transport types for convenience
pub use nros_rmw::{
    ActionEndpointHashes, ActionInfo, QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy,
    QoSPolicyMask, QoSProfile, QoSReliabilityPolicy, ServiceInfo, TopicInfo, TransportConfig,
    TransportError,
};

// Re-export RMW protocol traits so thin wrappers (nros-c, nros-cpp) can
// pull them through nros-node instead of going around it. Phase 91.B.
pub use nros_rmw::{
    ClientTrait, Publisher, ServiceTrait, Session, Subscription as SubscriptionTrait,
};

// Re-export action protocol types from nros-core. Same motivation as the
// RMW trait re-exports above — keeps thin wrappers off the
// nros-core::* path. Phase 91.B5.
pub use nros_core::{CancelResponse, CancelResponseCode, GoalResponse, GoalStatusCode, GoalUuid};
#[allow(deprecated)]
pub use nros_core::{CancelReturnCode, GoalId, GoalStatus};

// Re-export lifecycle protocol types. Phase 91.B2.
pub use nros_core::lifecycle::{LifecycleState, LifecycleTransition, TransitionResult};

// Re-export CDR ser/de types so the C-side serialization helpers in
// nros-c/src/cdr.rs don't have to reach past nros-node either. These
// are themselves re-exports from nros-serdes via nros-core; collecting
// them here keeps the import boundary uniform. Phase 91.B6.
pub use nros_core::{
    CdrReader, CdrWriter, DHeaderMark, DHeaderScope, DeserError, EncodingVersion, SerError,
};

// Re-export safety types when feature is enabled
#[cfg(feature = "safety-e2e")]
pub use nros_rmw::{IntegrityStatus, SafetyValidator};
// GitHub #7383 -- one safety subscription dispatch: a message or a refusal.
#[cfg(feature = "safety-e2e")]
pub use executor::SafetyEvent;
// Issue 2947: the root namespace has one spelling, `/`.
pub use nros_rmw::{ROOT_NAMESPACE, canonical_namespace, same_namespace};

// Re-export publisher/subscriber options (topic + QoS; backend-agnostic).
pub use node::{PublisherOptions, SubscriptionOptions};

/// rclrs's node options and `IntoNodeOptions`.
pub use node_options::{IntoNodeOptions, NodeOptions};
/// rclrs's per-entity options and `IntoPrimitiveOptions`.
pub use primitive_options::{IntoPrimitiveOptions, PrimitiveOptions};

// Re-export session mode (used by ExecutorConfig)
pub use nros_rmw::SessionMode;

// Re-export timer types
pub use timer::{
    TimerCallInfo, TimerCallbackFn, TimerDuration, TimerHandle, TimerMode, TimerState,
};

// Re-export lifecycle types
pub use lifecycle::{LifecycleCallbackFn, LifecycleError, LifecyclePollingNode};

// Re-export types that don't depend on RMW (always available)
pub use executor::{
    BOOT_SET_DOMAIN, BOOT_SET_LOCATOR, BOOT_SET_NAMESPACE, BOOT_SET_NODE_NAME, BOOT_SET_RMW,
    BakedBootConfig, BindError, BootConfig, BootConfigError, CallbackGroupRef,
    DOMAIN_ID_EXPLICIT_ZERO_C_ABI, DOMAIN_ID_MAX, DeferNotify, EnvRung, ExecutorConfig,
    ExecutorSemantics, GuardCondition, HandleId, HandleSet, InvocationMode, NROS_BOOT_CONFIG_MAGIC,
    NROS_BOOT_CONFIG_VERSION, NodeError, RawAcceptedCallback, RawCancelCallback,
    RawDefaultResponse, RawGoalCallback, RawRequestId, RawResponseCallback,
    RawResponseRequestIdCallback, RawServiceCallback, RawServiceRequestIdCallback,
    RawSubscriptionCallback, ReadinessSnapshot, ShutdownCallbackFn, ShutdownCallbackHandle,
    ShutdownPhase, SpinOnceResult, SpinOptions, SpinPeriodPollingResult, Trigger,
    baked_domain_from_c_abi, default_response_of,
};
// phase-521 W6 — the two entry spin budgets.
pub use executor::{ENTRY_IDLE_BUDGET, ENTRY_POLL_BUDGET};
// Issue 1971 -- the launch remap table (RFC-0107 step 1).
pub use executor::{
    BadLaunchRemap, BadSessionProperties, LaunchRemap, MAX_SESSION_PROPERTIES, SessionProperty,
    launch_remaps, lent_session_properties, session_properties, set_launch_remaps,
    set_session_properties, stated_session_mode, with_session_properties,
};

// Re-export RMW-dependent executor types
#[cfg(any(has_rmw, test))]
pub use executor::streamed::{StreamChunkCb, StreamSizeCb, publish_streamed_or_stage};
#[cfg(any(has_rmw, test))]
pub use executor::{
    ActionClient, ActionClientCore, ActionServer, ActionServerCore, ActionServerHandle,
    ActionServerRawHandle, ActiveGoal, CallbackGroup, CompletedGoal, Completion, CompletionCell,
    EmbeddedPublisher, EmbeddedRawPublisher, EmbeddedServiceClient, EmbeddedServiceServer,
    Executor, FeedbackStream, GoalFeedbackStream, LoanError, Node, NodeHandle, Promise,
    PublishLoan, RawActionClientSpec, RawActionServerSpec, RawActiveGoal, RawServiceClient,
    RawServiceServer, RawSubscription, RecvView, RemapRefused, SessionHandle, Subscription,
    action_channel_type, executor_storage_layout, executor_storage_layout_with,
    executor_storage_u64_len,
};
#[cfg(any(has_rmw, test))]
pub use executor::{
    ExecutorInlineStorage, ExecutorSizing, INLINE_BACKING_U64S, INLINE_SIZING, OwnedSessionSlot,
    RegionUnit, RegionUnits, levels_backing_bytes, levels_executor_sizing,
    sched_task_backing_bytes, sched_task_executor_sizing, sched_task_sizing,
};

// issue 0687 — the selector's CAP (its reader lives at the hosted edge, in
// `nros::env`) and the hosted wall clock the edge installs on a resolved
// config. Both are consumed by `nros`, which builds what this crate takes.
pub use executor::{RMW_SELECTOR_CAP, default_epoch_us_fn};

// Phase 173.5 — bridge multi-session spec (consumed by the generated
// orchestration package's `Executor::open_multi`). Gated to match
// `executor::SessionSpec` (needs the cffi vtable surface).
#[cfg(all(any(has_rmw, test), feature = "rmw-cffi"))]
pub use executor::SessionSpec;

#[cfg(all(feature = "alloc", any(has_rmw, test)))]
pub use executor::SpinPeriodResult;

// ---------------------------------------------------------------------------
// phase-361 W8.e / issue 0594 — capabilities REQUIRE the heap / the standard
// library, they do not enable it. Turning `alloc` or `std` on for the user
// silently changes what their firmware image is; naming the feature they must
// add does not.
// ---------------------------------------------------------------------------
// Issue 1812 — the parameter store (`param-store` since issue 1897) no longer
// requires `alloc`. The store, the
// service state, the shared buffer pair and the staging slot a remote set
// decodes into are all CARVED from the executor backing when the build knows
// the image builds a store (`nros_params::IMPLIED_STORE_SLOTS`). Without a
// heap there is no fallback for a build that does not know, so that build is
// refused HERE, naming the knob, rather than at the first declaration.
// (`lifecycle-services` keeps its own guard below: its processor is still
// boxed, which is a separate item.)
// Issue 1812 -- a heap-free param store needs a carve.
#[cfg(all(feature = "param-store", not(feature = "alloc"), any(has_rmw, test)))]
const _: () = assert!(
    nros_params::IMPLIED_STORE_SLOTS > 0,
    "`param-store` without `alloc` needs the parameter store carved from the executor \
     backing, and this build carves none: set NROS_PARAMS_STORE=1 (sized by \
     NROS_PARAMS_MAX_PARAMETERS), or declare `params:` in the contract / `param_services` in the \
     bringup, or add \"alloc\" to this crate's features"
);
#[cfg(all(feature = "profile-mode", not(feature = "alloc")))]
compile_error!("`profile-mode` records into a heap-allocated table: add \"alloc\"");
#[cfg(all(feature = "lifecycle-services", not(feature = "alloc")))]
compile_error!("`lifecycle-services` allocates: add \"alloc\" to this crate's features");
// phase-359 W10 — the forwarder's WORKER is a platform task now, not a
// `std::thread`, and it signals a `NodeWake` rather than a `Condvar`. Two of
// the three requirements are therefore no longer `std`: it needs the heap for
// its context (`alloc`) and a linked platform for `nros_platform_task_*` /
// `nros_platform_wake_*` (`rmw-cffi`, the same proxy `node_wake` uses).
//
// `std` REMAINS required, for one reason with a known end: the wake state it
// forwards into is still `WakeCtx`, the condvar-carrying type gated on `std`.
// Deleting that type — the campaign's next W10 step, and the one this port
// unblocked — is what removes this line.
#[cfg(all(feature = "signal-fd-wake", not(feature = "alloc")))]
compile_error!("`signal-fd-wake` allocates: add \"alloc\" to this crate's features");
#[cfg(all(feature = "signal-fd-wake", not(feature = "rmw-cffi")))]
compile_error!(
    "`signal-fd-wake` needs the platform task + wake ABI: add \"rmw-cffi\" to this crate's features"
);
// phase-359 W10 — this guard said `signal-fd-wake` "still reaches the std-gated
// `WakeCtx`: add \"std\" (phase-359 W10 removes this)". It did remove it: the
// wake context is `alloc`-gated, its worker is a platform task, and the only
// `std::` left in `WakeSignalFd` is a comment about what it stopped returning.
// What the feature actually needs is the allocator the context is built on.
#[cfg(all(feature = "signal-fd-wake", not(feature = "alloc")))]
compile_error!("`signal-fd-wake` builds on the `alloc`-gated wake context: add \"alloc\"");
// issue 0687 — `env` used to be declared here, and to require `std` for the
// same reason every capability in this block does. It is gone: reading the
// process environment moved to the hosted edge (`nros::env`), so the guard has
// nothing left to guard. What replaced it is a VALUE — `ExecutorConfig::
// resolve_with` takes an `EnvRung` — which needs no capability at all.
