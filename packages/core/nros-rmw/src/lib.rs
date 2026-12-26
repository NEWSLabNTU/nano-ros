//! RMW (ROS Middleware) abstraction layer for nros.
//!
//! This crate provides the middleware-agnostic transport traits that
//! backend crates (`nros-rmw-zenoh`, `nros-rmw-xrce`) implement.
//! Application code depends on these traits, not on a concrete backend,
//! so the transport can be swapped at compile time via Cargo features.
//!
//! # Trait hierarchy
//!
//! ```text
//! Rmw              — top-level factory, creates Sessions
//! └─ Session       — connection lifecycle, creates handles
//!    ├─ Publisher   — publish serialised messages
//!    ├─ Subscription  — receive messages (polling or callback)
//!    ├─ ServiceServer — request/reply (server side)
//!    └─ ServiceClient — request/reply (client side)
//! ```
//!
//! See [`traits`] for the full trait definitions.
//!
//! # Features
//!
//! - `alloc` — Enable heap allocation
//!
//! # Synchronization Backends
//!
//! - `sync-spin` — Use `spin::Mutex` (default, works everywhere)
//! - `sync-critical-section` — Use critical sections (RTIC/Embassy compatible)

#![no_std]

// phase-359 W10 — no `std` feature; the test harness is hosted.
#[cfg(test)]
extern crate std;

#[cfg(feature = "alloc")]
extern crate alloc;

pub mod correlation;
pub mod custom_transport;
// The declared-QoS rule, shared by the executor and the build-time endpoint
// join so the two cannot disagree about which registration is refused.
pub mod census;
pub mod declared_qos_rule;
pub mod event;
// issue 1551 — the one spelling of a fallible `Box::new` (`Box::try_new` is
// unstable) for entity-creation paths that have an error return.
#[cfg(feature = "alloc")]
pub mod fallible;
pub mod namespace;
pub mod service_inbox;
pub mod sync;
pub mod traits;
pub mod type_descriptor;

#[cfg(feature = "safety-e2e")]
pub mod safety;

// GitHub #7325 -- E2E companion frames from stock ROS 2 publishers.
#[cfg(feature = "safety-e2e")]
pub mod companion;
// GitHub #7556 -- the companion message's byte layout, ungated: the build's
// sizing reads it without the runtime.
pub mod companion_layout;
// GitHub #7703 -- the hash a type is keyed with for the backend's ROS edition.
pub mod type_hash;

// Phase 108 — status-event surface.
pub use event::{
    CountStatus, DeadlineMissedStatus, EventCallback, EventKind, EventPayload,
    IncompatibleTypeCounter, IncompatibleTypeStatus, LivelinessChangedStatus, MatchedCounter,
    MatchedStatus, MessageLostStatus, QosIncompatibleStatus, payload_from_raw,
};
pub use namespace::{ROOT_NAMESPACE, canonical_namespace, same_namespace};

// Issue 2009 — the one request/reply correlation rule every client surface
// applies to the ids `ClientTrait` carries.
pub use correlation::{
    MAX_STALE_DRAIN_PER_POLL, ReplyMatcher, RequestCorrelator, SEQUENCE_ID_UNKNOWN, SendRefusal,
    take_correlated, take_matched,
};

// Phase 115.A — runtime-pluggable custom transport vtable.
pub use custom_transport::{
    NROS_TRANSPORT_OPS_ABI_VERSION_V1, NrosTransportOps, peek_custom_transport,
    set_custom_transport, take_custom_transport,
};

// phase-461 W2 -- the caller-owned service inbox seam.
pub use service_inbox::{CallerInbox, CallerInboxStorage, InboxEntry, ServiceInboxSpec};

// Phase 248 (C2) — generic per-type descriptor registration seam.
pub use type_descriptor::{
    TypeDescriptorRegistrar, has_type_descriptor_registrar, register_type_descriptor,
    set_type_descriptor_registrar,
};

// Re-export safety types when feature is enabled
#[cfg(feature = "safety-e2e")]
pub use safety::{
    CRC_INPUT_VERSION, FRESHNESS_STAMP_FLOOR_NS, FUTURE_STAMP_TOLERANCE_MS, IntegrityStatus,
    SafetyValidator, ValidatedTake, crc32, frame_age_ms, frame_crc, set_time_base_valid,
    stamp_ahead_ms, time_base_valid,
};

// Re-export main types
pub use traits::{
    ActionEndpointHashes, ActionInfo, BestAvailablePeers, BestAvailableRole, ClientTrait,
    DEPTH_SYSTEM_DEFAULT, DURATION_BEST_AVAILABLE_MS, DURATION_INFINITE_MS, GraphEndpointInfo,
    GraphEntityKind, Locality, LocatorProtocol, Publisher, QoSDurabilityPolicy, QoSHistoryPolicy,
    QoSLivelinessPolicy, QoSOverride, QoSOverrideCode, QoSOverrideRole, QoSOverrideRow,
    QoSOverrideTable, QoSOverrideValue, QoSPolicyMask, QoSProfile, QoSReliabilityPolicy,
    QoSSystemDefaults, ReadinessSource, RefusedLen, Rmw, RmwConfig, ServiceInfo, ServiceRequest,
    ServiceTrait, Session, SessionMode, Subscription, TopicInfo, Transport, TransportConfig,
    TransportError, decode_qos_override, decode_qos_override_parts, decode_qos_override_role,
    decode_qos_override_value, duration_to_qos_ms, locator_protocol, publish_staged_stream,
    qos_override_policy, qos_override_role, resolve_best_available_on, validate_locator,
};

// Re-export `MessageInfo` from nros-core so backends implementing
// `Subscription::take_serialized_with_info` don't need their own direct
// nros-core dep.
pub use nros_core::MessageInfo;
// Issue 1495 — and the `Time` its setters take, so a seam that BUILDS a
// `MessageInfo` from a C backend's `rmw_message_info_t` (nros-rmw-cffi's
// `take_with_info` dispatch) can name it without a direct nros-core dep.
pub use nros_core::Time;
// Issue 1942 — and the per-request metadata [`ServiceTrait::request_info`]
// returns, for the same reason. Re-exported as `ServiceRequestInfo`, NOT under
// its own name: this crate's `ServiceInfo` is the service DESCRIPTOR a
// `create_service` call takes, and two unrelated types under one name is how
// issue 1942 stayed hidden (the facade re-exported the descriptor as rclrs's
// `ServiceInfo` until phase-506 W1).
pub use nros_core::{REQUEST_WRITER_GUID_SIZE, RequestId, ServiceInfo as ServiceRequestInfo};

// Same reason, one method over: [`Publisher::get_gid`]'s return type is
// `[u8; PUBLISHER_GID_SIZE]`, so a backend implementing it — or a caller
// sizing a buffer for it — would otherwise need a direct nros-core dep to
// name the width of a signature this crate declares. `pad_publisher_gid`
// rides along because a backend whose identity is narrower than 24 bytes
// must zero-extend through it rather than inventing its own padding (the
// phase-467 RMW gap-closure design study's Q1).
pub use nros_core::{PUBLISHER_GID_SIZE, pad_publisher_gid};

// Phase 99 — zero-copy raw API: SlotLending / SlotBorrowing traits.
// Backends opt in by impl'ing these (and forwarding their own `lending`
// feature to `nros-rmw/lending`).
#[cfg(feature = "lending")]
pub use traits::{SlotBorrowing, SlotLending};
