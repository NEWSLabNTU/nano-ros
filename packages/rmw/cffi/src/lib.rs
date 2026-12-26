//! C function table adapter for nros RMW backends.
//!
//! This crate provides a vtable-based bridge so that backends written in C,
//! C++, Zig, Ada, or any language with a C-compatible ABI can implement the
//! nros `Session` / `Publisher` / `Subscription` / service traits without
//! writing Rust code.
//!
//! # Usage (C backend implementor)
//!
//! 1. Include `<nros/rmw_vtable.h>`
//! 2. Implement all function pointers in `nros_rmw_vtable_t`
//! 3. Call `nros_rmw_cffi_register_named("<name>", &my_vtable)` before creating sessions
//!
//! # Usage (Rust consumer)
//!
//! Enable the `rmw-cffi` feature on `nros` and use `Executor<CffiSession>`.

#![no_std]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "std")]
extern crate std;

use core::{
    cell::{Cell, UnsafeCell},
    ffi::c_void,
    sync::atomic::Ordering,
};

// RFC-0054 (phase-299 W1.3) — committed bindgen output from
// `packages/core/nros-rmw-abi/include/nros/*.h`. This module is the ONLY
// definition of the RMW ABI types (`nros_rmw_*_t`); the `NrosRmw*` names
// below are compat aliases over the generated items.
// (bindgen emits the vtable fn-pointer types inline, which trips
// clippy::type_complexity under `-D warnings`; allowed here rather than
// editing the generated file.)
#[allow(clippy::type_complexity)]
pub mod generated;
pub use generated::*;

// GitHub #7325 -- `rmw_subscription_options_t.e2e_companion`, both ways: `0`
// for none, else the present bit plus the Data ID (`0` is a valid Data ID).
pub(crate) fn e2e_companion_to_c(data_id: Option<u16>) -> u32 {
    data_id.map_or(0, |id| {
        NROS_RMW_E2E_COMPANION_PRESENT as u32 | u32::from(id)
    })
}

// Read by the backend side, `rust_adapter` (behind `alloc`), and the test.
#[cfg(any(feature = "alloc", test))]
pub(crate) fn e2e_companion_from_c(field: u32) -> Option<u16> {
    (field & NROS_RMW_E2E_COMPANION_PRESENT as u32 != 0).then_some((field & 0xFFFF) as u16)
}

// GitHub #7719 -- a companion subscription's plain bit and bound, as the
// backend side reads them back: `(max_latency_ms, plain)`.
#[cfg(any(feature = "alloc", test))]
pub(crate) fn e2e_receive_from_c(field: u32, max_latency_ms: u32) -> (Option<u32>, bool) {
    if e2e_companion_from_c(field).is_none() {
        return (None, false);
    }
    (
        (max_latency_ms != 0).then_some(max_latency_ms),
        field & NROS_RMW_E2E_COMPANION_PLAIN as u32 != 0,
    )
}

#[cfg(test)]
mod e2e_companion_field_tests {
    use super::*;

    #[test]
    fn the_companion_data_id_round_trips_through_the_c_field() {
        for id in [None, Some(0u16), Some(0x0101), Some(0xFFFF)] {
            assert_eq!(e2e_companion_from_c(e2e_companion_to_c(id)), id, "{id:?}");
        }
        assert_eq!(
            e2e_companion_to_c(None),
            0,
            "an ordinary subscription is all zero"
        );
        assert_ne!(
            e2e_companion_to_c(Some(0)),
            0,
            "Data ID 0 is still a companion"
        );
    }

    // GitHub #7719.
    #[test]
    fn the_plain_bit_and_bound_round_trip_and_leave_the_data_id_alone() {
        let plain = e2e_companion_to_c(Some(0x0101)) | NROS_RMW_E2E_COMPANION_PLAIN as u32;
        assert_eq!(e2e_companion_from_c(plain), Some(0x0101));
        assert_eq!(e2e_receive_from_c(plain, 250), (Some(250), true));
        assert_eq!(
            e2e_receive_from_c(e2e_companion_to_c(Some(7)), 0),
            (None, false),
            "0 ms is no bound"
        );
        assert_eq!(
            e2e_receive_from_c(NROS_RMW_E2E_COMPANION_PLAIN as u32, 250),
            (None, false),
            "nothing without the present bit"
        );
    }
}

use nros_rmw::{
    ClientTrait, GraphEndpointInfo, GraphEntityKind, MessageInfo, Publisher, QoSDurabilityPolicy,
    QoSHistoryPolicy, QoSLivelinessPolicy, QoSProfile, QoSReliabilityPolicy,
    REQUEST_WRITER_GUID_SIZE, RequestId, ServiceInfo, ServiceRequest, ServiceRequestInfo,
    ServiceTrait, Session, TopicInfo, TransportError,
};

// Phase 115.L.0 — generic Rust→C-vtable adapter. Lives behind the
// `alloc` feature because each entity handle is boxed for stable
// address mgmt; every nros backend already requires alloc.
#[cfg(feature = "alloc")]
pub mod rust_adapter;

#[cfg(feature = "alloc")]
pub use rust_adapter::{RustBackend, RustBackendAdapter};

// Issue 1940 — per-entity wake registration, both sides of the vtable.
mod entity_wake;
use entity_wake::{WakerSlot, runtime_entity_wake};

// GitHub #7833 — the refused QoS policies, across the vtable's one code.
mod refused_qos;

// Issue 2410 — the one spelling of "a status on a path with no error channel".
mod status_report;
use status_report::{StatusSite, status_ok};

// The written spelling of an endpoint name, carried past the vtable to the
// recording backend; see the module.
pub mod written_name;
pub use written_name::{CompanionOfScope, WrittenNameScope};

// Phase 249 P4b.1 — `.init_array` ctor self-registration
// (`nros_rmw_register_backend!` macro lives here).
pub mod section;

// ============================================================================
// Phase 102.1 / RFC-0054 — `rmw_ret_t` named return codes
// ============================================================================
//
// The constants live in `generated` (from `<nros/rmw_ret.h>`); only the
// compat alias and the re-typed `OK` shadow live here.

/// Compat alias for the generated `rmw_ret_t` typedef.
/// Zero on success; negative on error.
pub type NrosRmwRet = rmw_ret_t;

/// `$NROS_RMW_TRACE_OPEN` is set, whatever its value: read through the
/// row's reader (`nros_env`, RFC-0140 D11), so the open trace below needs no
/// `std` (phase-359 W10 stage B).
#[cfg(target_os = "linux")]
fn trace_open_enabled() -> bool {
    nros_env::is_on(&nros_env::NROS_RMW_TRACE_OPEN)
}

// Anchor every C-stub-transport symbol so they survive
// `--gc-sections` when integration tests link against
// libnros_rmw_cffi. Only compiled when the c-stub-test feature
// is on; otherwise no C anchor + no toolchain dep.
#[cfg(feature = "c-stub-test")]
unsafe extern "C" {
    fn nros_c_stub_make_ops(out: *mut core::ffi::c_void);
    fn nros_c_stub_reset_counters();
    fn nros_c_stub_get_open_calls() -> u32;
    fn nros_c_stub_get_close_calls() -> u32;
    fn nros_c_stub_get_write_calls() -> u32;
    fn nros_c_stub_get_read_calls() -> u32;
}
#[cfg(feature = "c-stub-test")]
#[doc(hidden)]
pub fn _c_stub_transport_vtable_anchor() -> [*const core::ffi::c_void; 6] {
    [
        nros_c_stub_make_ops as *const _,
        nros_c_stub_reset_counters as *const _,
        nros_c_stub_get_open_calls as *const _,
        nros_c_stub_get_close_calls as *const _,
        nros_c_stub_get_write_calls as *const _,
        nros_c_stub_get_read_calls as *const _,
    ]
}
/// Map a `TransportError` to the corresponding `rmw_ret_t` code.
///
/// By-reference because `TransportError` carries a `String` on its
/// dynamic-diagnostic variant and is not `Copy`. The string itself is
/// dropped at the boundary — embedded RMW callers cannot afford a
/// thread-local error buffer.
pub fn ret_from_error(err: &TransportError) -> NrosRmwRet {
    match err {
        TransportError::Timeout => NROS_RMW_RET_TIMEOUT,
        TransportError::WouldBlock => NROS_RMW_RET_WOULD_BLOCK,
        TransportError::TooLarge => NROS_RMW_RET_MESSAGE_TOO_LARGE,
        TransportError::BufferTooSmall => NROS_RMW_RET_BUFFER_TOO_SMALL,
        TransportError::MessageTooLarge => NROS_RMW_RET_MESSAGE_TOO_LARGE,
        TransportError::InvalidArgument => NROS_RMW_RET_INVALID_ARGUMENT,
        // Issue 0468 — InvalidConfig used to borrow INVALID_ARGUMENT, so a
        // capacity the BUILD cannot honour arrived looking like a caller
        // passing something wrong. It has its own code now.
        TransportError::InvalidConfig => NROS_RMW_RET_INVALID_CONFIG,
        TransportError::Unsupported => NROS_RMW_RET_UNSUPPORTED,
        TransportError::BadAlloc => NROS_RMW_RET_BAD_ALLOC,
        TransportError::IncompatibleQos(_) => NROS_RMW_RET_INCOMPATIBLE_QOS,
        TransportError::TopicNameInvalid => NROS_RMW_RET_TOPIC_NAME_INVALID,
        TransportError::NodeNameNonExistent => NROS_RMW_RET_NODE_NAME_NON_EXISTENT,
        TransportError::LoanNotSupported => NROS_RMW_RET_LOAN_NOT_SUPPORTED,
        TransportError::NoData => NROS_RMW_RET_NO_DATA,
        TransportError::IncompatibleAbi => NROS_RMW_RET_INCOMPATIBLE_ABI,
        TransportError::SessionLost => NROS_RMW_RET_SESSION_LOST,
        // Phase 155.B.3 — distinguish wire-level connection failure
        // from generic backend error so the FreeRTOS / RV64 C+C++
        // `init -> -X` logs identify the actual class. zenoh-pico's
        // `ZpicoError::Session` (zpico_open returned -3) and
        // `ZpicoError::Generic` (zpico_init returned -1) both flow
        // through `ZpicoError → ConnectionFailed`; the cmake-built
        // FreeRTOS C/C++ tests will now surface NOT_FOUND (the
        // user-side mapping in `rclc_support_init`) instead of the
        // generic RCL_RET_ERROR catch-all.
        TransportError::ConnectionFailed | TransportError::Disconnected => {
            NROS_RMW_RET_CONNECTION_FAILED
        }
        // Everything else collapses to NROS_RMW_RET_ERROR. Backends
        // that want fine-grained reporting should adopt the named
        // variants above (Phase 102.2 sweep).
        _ => NROS_RMW_RET_ERROR,
    }
}

/// Map a `rmw_ret_t` returned by a C-side vtable function back to
/// a `TransportError` for the Rust caller. Inverse of `ret_from_error`
/// — used when `nros-rmw-cffi`'s `CffiSession` etc. receive a code
/// from the registered C backend.
///
/// `NROS_RMW_RET_OK` is mapped to `TransportError::Backend("ok")` as a
/// programming-error sentinel; callers should branch on the success
/// path before calling this. Unknown negative codes collapse to the
/// generic `TransportError::Backend("unknown rmw_ret_t")` so a future
/// constant added to the C header degrades gracefully on the Rust side.
pub fn error_from_ret(ret: NrosRmwRet) -> TransportError {
    match ret {
        NROS_RMW_RET_OK => {
            TransportError::Backend("ok (logic error: positive ret_t at error site)")
        }
        NROS_RMW_RET_ERROR => TransportError::Backend("rmw_ret error"),
        NROS_RMW_RET_TIMEOUT => TransportError::Timeout,
        NROS_RMW_RET_BAD_ALLOC => TransportError::BadAlloc,
        NROS_RMW_RET_INVALID_ARGUMENT => TransportError::InvalidArgument,
        NROS_RMW_RET_INVALID_CONFIG => TransportError::InvalidConfig,
        NROS_RMW_RET_UNSUPPORTED => TransportError::Unsupported,
        // phase-417 G7 — `NONE`, and that is the honest answer rather than a
        // default: `rmw_ret_t` is one integer, so a C backend's refusal
        // crosses this boundary with no policy attached. `policy_name()`
        // then reports `None` and the diagnostic says the backend named no
        // policy, instead of naming one nobody identified.
        NROS_RMW_RET_INCOMPATIBLE_QOS => {
            TransportError::IncompatibleQos(nros_rmw::QoSPolicyMask::NONE)
        }
        NROS_RMW_RET_TOPIC_NAME_INVALID => TransportError::TopicNameInvalid,
        NROS_RMW_RET_NODE_NAME_NON_EXISTENT => TransportError::NodeNameNonExistent,
        NROS_RMW_RET_LOAN_NOT_SUPPORTED => TransportError::LoanNotSupported,
        NROS_RMW_RET_NO_DATA => TransportError::NoData,
        NROS_RMW_RET_WOULD_BLOCK => TransportError::WouldBlock,
        NROS_RMW_RET_BUFFER_TOO_SMALL => TransportError::BufferTooSmall,
        NROS_RMW_RET_MESSAGE_TOO_LARGE => TransportError::MessageTooLarge,
        NROS_RMW_RET_INCOMPATIBLE_ABI => TransportError::IncompatibleAbi,
        // Phase 155.B.3 — inverse of `ret_from_error`'s
        // `ConnectionFailed | Disconnected → CONNECTION_FAILED`
        // mapping. Decodes the new vtable-level code back to the
        // `TransportError::ConnectionFailed` variant; downstream
        // `transport_error_to_ret` in nros-c surfaces it as
        // `RCLC_RET_NOT_FOUND` (-4) to the user.
        NROS_RMW_RET_CONNECTION_FAILED => TransportError::ConnectionFailed,
        NROS_RMW_RET_SESSION_LOST => TransportError::SessionLost,
        _ => TransportError::Backend("unknown rmw_ret_t"),
    }
}

// ============================================================================
// Phase 102.3 / RFC-0054 — typed entity structs (defined in `generated`)
// ============================================================================
//
// The `nros_rmw_*_t` structs live in `generated` (from
// `<nros/rmw_entity.h>`); the `NrosRmw*` names are compat aliases.

// The trait-level infinite spelling and the header's sentinel are the
// same value by contract; a header edit that drifts one fails here.
const _: () = assert!(nros_rmw::DURATION_INFINITE_MS as i64 == NROS_RMW_DURATION_INFINITE_MS);

// The trait's gid width and the ABI header's are the same number by contract,
// which is the whole point of the phase-467 RMW gap-closure design study's
// Q1(a) — `Publisher::get_gid` hands its bytes straight into `rmw_gid_t::data`
// and back, so a header edit that drifts one fails here rather than
// truncating an identifier at the seam.
const _: () = assert!(nros_rmw::PUBLISHER_GID_SIZE == RMW_GID_STORAGE_SIZE as usize);

/// Compat alias for the generated `rmw_qos_profile_t`.
pub type NrosRmwQos = rmw_qos_profile_t;
/// Compat alias for the generated `rmw_gid_t`.
pub type NrosRmwGid = rmw_gid_t;
/// Compat alias for the generated `rmw_session_t`.
pub type NrosRmwSession = rmw_session_t;
/// Session creation options; NULL means every default.
pub type NrosRmwSessionOptions = rmw_session_options_t;
/// A graph node. The first argument of the four `create_*`
/// slots, in place of the fabricated per-call session view they used to take.
pub type NrosRmwNode = rmw_node_t;
/// Compat alias for the generated `rmw_publisher_t`.
pub type NrosRmwPublisher = rmw_publisher_t;
/// Compat alias for the generated `rmw_subscription_t`.
pub type NrosRmwSubscription = rmw_subscription_t;

/// A vtable with every slot NULL — the base for struct-update syntax.
///
/// A vtable literal must name EVERY field, and this crate's
/// tests build 26 of them. Adding a slot therefore meant adding one `None,`
/// line to each, twenty-six times: tedious, and a place to miss one. The
/// compiler catches a miss, but only after the diff has grown by the slot count
/// times twenty-six. With this, a test names the slots it actually scripts and
/// ends with `..EMPTY_VTABLE`, so a new slot costs one line in the header and
/// nothing here.
///
/// Deliberately a `const` and not a `Default` impl: `Default` would make an
/// all-NULL vtable constructible by accident, and an all-NULL vtable is exactly
/// what `nros_rmw_cffi_register_named` must REFUSE. A const used
/// explicitly as a literal's base cannot be reached that way.
pub const EMPTY_VTABLE: NrosRmwVtable = NrosRmwVtable {
    create_session: None,
    destroy_session: None,
    drive_io: None,
    create_publisher: None,
    destroy_publisher: None,
    publish: None,
    create_subscription: None,
    destroy_subscription: None,
    take: None,
    has_data: None,
    create_service: None,
    destroy_service: None,
    take_request: None,
    has_request: None,
    send_response: None,
    create_client: None,
    destroy_client: None,
    send_request: None,
    take_response: None,
    subscription_event_init: None,
    subscription_take_event: None,
    publisher_take_event: None,
    publisher_event_init: None,
    publisher_assert_liveliness: None,
    next_deadline_ms: None,
    set_wake_callback: None,
    borrow_loaned_message: None,
    publish_loaned_message: None,
    return_loaned_message_from_publisher: None,
    take_loaned_message: None,
    return_loaned_message_from_subscription: None,
    service_server_is_available: None,
    take_sequence: None,
    publish_streamed: None,
    ping_session: None,
    subscription_supports_in_place: None,
    process_raw_in_place: None,
    get_implementation_identifier: None,
    get_serialization_format: None,
    feature_supported: None,
    get_gid_for_publisher: None,
    publisher_count_matched_subscriptions: None,
    subscription_count_matched_publishers: None,
    publisher_get_actual_qos: None,
    subscription_get_actual_qos: None,
    client_request_publisher_get_actual_qos: None,
    client_response_subscription_get_actual_qos: None,
    service_request_subscription_get_actual_qos: None,
    service_response_publisher_get_actual_qos: None,
    publisher_wait_for_all_acked: None,
    take_with_info: None,
    take_loaned_message_with_info: None,
    get_node_names: None,
    get_topic_names_and_types: None,
    get_service_names_and_types: None,
    get_publisher_names_and_types_by_node: None,
    get_subscriber_names_and_types_by_node: None,
    get_service_names_and_types_by_node: None,
    get_client_names_and_types_by_node: None,
    get_publishers_info_by_topic: None,
    get_subscriptions_info_by_topic: None,
    count_publishers: None,
    count_subscribers: None,
    node_get_graph_guard_condition: None,
    create_node: None,
    destroy_node: None,
    set_log_severity: None,
    supported_qos_policies: None,
    subscription_set_on_new_message_callback: None,
    service_set_on_new_request_callback: None,
    client_set_on_new_response_callback: None,
    count_clients: None,
    count_services: None,
    get_gid_for_client: None,
    event_type_is_supported: None,
    take_request_with_info: None,
    take_response_with_info: None,
    readiness_source: None,
    publish_on_demand: None,
    publisher_mark_runtime_created: None,
    subscription_mark_runtime_created: None,
    service_mark_runtime_created: None,
    client_mark_runtime_created: None,
    set_link_callback: None,
};

/// Compat alias for the generated `rmw_service_t`.
pub type NrosRmwService = rmw_service_t;
/// Compat alias for the generated `rmw_client_t`.
pub type NrosRmwClient = rmw_client_t;
/// Compat alias for the generated `nros_rmw_vtable_t`.
pub type NrosRmwVtable = nros_rmw_vtable_t;

// The generated struct intentionally derives only Copy/Clone/Debug;
// consumers (and the hand-written predecessor) compare QoS profiles.
impl PartialEq for rmw_qos_profile_t {
    fn eq(&self, other: &Self) -> bool {
        self.reliability == other.reliability
            && self.durability == other.durability
            && self.history == other.history
            && self.liveliness_kind == other.liveliness_kind
            && self.depth == other.depth
            && self.deadline_ms == other.deadline_ms
            && self.lifespan_ms == other.lifespan_ms
            && self.liveliness_lease_ms == other.liveliness_lease_ms
            && self.avoid_ros_namespace_conventions == other.avoid_ros_namespace_conventions
    }
}
impl Eq for rmw_qos_profile_t {}

// The QoS profile constants below are `#define` struct-literal macros in the
// C header; bindgen does not translate function-like/struct-literal macros,
// so the Rust-side literals stay here (built from the generated types).
//
// Phase 376 W5/B2 — these used BARE INTEGERS with the policy name in a
// trailing comment (`reliability: 1, // RELIABLE`). When the values took
// upstream's numbering, every one of them kept compiling and started meaning a
// different policy: `history: 0` went from KEEP_LAST to SYSTEM_DEFAULT and
// `reliability: 0` from BEST_EFFORT to SYSTEM_DEFAULT. A comment is not a
// binding. They name the generated constant now, so the next renumbering is a
// compile error or nothing at all.
//
// issue 1256 / phase-454 W1 — and the DEPTHS now name the SSoT for the same
// reason the policies name the generated enums. They were bare integers
// (`depth: 10`, `depth: 5`, `depth: 1000`) with the upstream profile in a doc
// comment above, which is the shape the paragraph above is about, one field
// over. `QoSProfile::QOS_PROFILE_*` is the tree's one statement of what
// upstream's profiles are (`nros-rmw/src/traits.rs`, gated field-by-field
// against `docs/reference/rmw-qos-profiles.txt`), so these read it.

/// The SSoT's depth, narrowed to the width the C ABI carries.
///
/// `as u16` would be a silent truncation, and `PARAMETERS` sits at 1000 — one
/// decimal place from a value this ABI cannot hold. Const-evaluated, so a table
/// depth past the ABI's reach is a COMPILE error at the profile that states it
/// rather than a subscription silently created at `depth % 65536`. The same
/// refusal `NrosRmwQos::try_from` makes at runtime (issue 0241), made where the
/// value is a constant and the check therefore costs nothing.
const fn abi_depth(depth: u32) -> u16 {
    assert!(
        depth <= u16::MAX as u32,
        "a QoS profile states a history depth the RMW C ABI's u16 cannot carry",
    );
    depth as u16
}

/// Standard `rmw_qos_profile_default`-equivalent.
pub const NROS_RMW_QOS_PROFILE_DEFAULT: NrosRmwQos = NrosRmwQos {
    reliability: generated::NROS_RMW_RELIABILITY_RELIABLE as u8,
    durability: generated::NROS_RMW_DURABILITY_VOLATILE as u8,
    history: generated::NROS_RMW_HISTORY_KEEP_LAST as u8,
    // SYSTEM_DEFAULT, not AUTOMATIC: upstream's `rmw_qos_profile_default`
    // and `_sensor_data` both leave liveliness at the sentinel. Issue 0829
    // corrected this on SYSTEM_DEFAULT and left the siblings; phase-428 W10.
    liveliness_kind: rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_SYSTEM_DEFAULT as u8,
    depth: abi_depth(nros_rmw::QoSProfile::QOS_PROFILE_DEFAULT.depth),
    _reserved0: 0,
    deadline_ms: 0,
    lifespan_ms: 0,
    liveliness_lease_ms: 0,
    avoid_ros_namespace_conventions: 0,
    _reserved1: [0; 3],
};

/// Standard `rmw_qos_profile_sensor_data`-equivalent.
pub const NROS_RMW_QOS_PROFILE_SENSOR_DATA: NrosRmwQos = NrosRmwQos {
    reliability: generated::NROS_RMW_RELIABILITY_BEST_EFFORT as u8,
    durability: generated::NROS_RMW_DURABILITY_VOLATILE as u8,
    history: generated::NROS_RMW_HISTORY_KEEP_LAST as u8,
    // SYSTEM_DEFAULT, not AUTOMATIC: upstream's `rmw_qos_profile_default`
    // and `_sensor_data` both leave liveliness at the sentinel. Issue 0829
    // corrected this on SYSTEM_DEFAULT and left the siblings; phase-428 W10.
    liveliness_kind: rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_SYSTEM_DEFAULT as u8,
    depth: abi_depth(nros_rmw::QoSProfile::QOS_PROFILE_SENSOR_DATA.depth),
    _reserved0: 0,
    deadline_ms: 0,
    lifespan_ms: 0,
    liveliness_lease_ms: 0,
    avoid_ros_namespace_conventions: 0,
    _reserved1: [0; 3],
};

/// Standard `rmw_qos_profile_services_default`-equivalent.
///
/// Stated independently rather than aliased to `_DEFAULT`. Upstream states it
/// as its own initialiser, and an alias makes a future divergence
/// unrepresentable -- the two profiles happen to agree today, which is not the
/// same as being the same profile.
pub const NROS_RMW_QOS_PROFILE_SERVICES_DEFAULT: NrosRmwQos = NrosRmwQos {
    ..NROS_RMW_QOS_PROFILE_DEFAULT
};

/// Standard `rmw_qos_profile_parameters`-equivalent.
pub const NROS_RMW_QOS_PROFILE_PARAMETERS: NrosRmwQos = NrosRmwQos {
    depth: abi_depth(nros_rmw::QoSProfile::QOS_PROFILE_PARAMETERS.depth),
    ..NROS_RMW_QOS_PROFILE_DEFAULT
};

/// Standard `rmw_qos_profile_system_default`-equivalent — **all sentinel**.
///
/// This once aliased `_DEFAULT`, which said the
/// constant carried no meaning of its own: `SYSTEM_DEFAULT` became a
/// byte-for-byte synonym for a concrete reliable / volatile / keep-last(10)
/// profile. Upstream's `rmw_qos_profile_system_default` names no concrete
/// policy at all, and the RMW resolves the absence — differently per backend
/// (`rmw_cyclonedds_cpp` → depth 1, `rmw_zenoh_cpp` → depth 42), which is why
/// no baked number here could be right.
///
/// Every field is now zero, so this is also what a `memset` of the struct
/// gives: the ABI stops having two answers for the same bytes. Mirrors
/// `NROS_RMW_QOS_PROFILE_SYSTEM_DEFAULT` in `nros/rmw_entity.h`.
pub const NROS_RMW_QOS_PROFILE_SYSTEM_DEFAULT: NrosRmwQos = NrosRmwQos {
    reliability: generated::NROS_RMW_RELIABILITY_SYSTEM_DEFAULT as u8,
    durability: generated::NROS_RMW_DURABILITY_SYSTEM_DEFAULT as u8,
    history: generated::NROS_RMW_HISTORY_SYSTEM_DEFAULT as u8,
    liveliness_kind: generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_SYSTEM_DEFAULT as u8,
    depth: abi_depth(nros_rmw::QoSProfile::QOS_PROFILE_SYSTEM_DEFAULT.depth),
    _reserved0: 0,
    deadline_ms: 0,
    lifespan_ms: 0,
    liveliness_lease_ms: 0,
    avoid_ros_namespace_conventions: 0,
    _reserved1: [0; 3],
};

// Phase-301 (issue 0241) — the QoS lowering is FALLIBLE: a depth the
// C ABI's u16 cannot represent is a create-time error, never a silent
// saturate. The duration fields are u32 ms on both sides (0 = unset,
// `NROS_RMW_DURATION_INFINITE_MS` = explicit infinite) and pass
// through unchanged; finer-grained callers lower via
// `nros_rmw::duration_to_qos_ms` (sub-ms CEILs to 1 ms, past-u32
// errors).
impl TryFrom<QoSProfile> for NrosRmwQos {
    type Error = TransportError;

    fn try_from(qos: QoSProfile) -> Result<Self, TransportError> {
        if qos.depth > u16::MAX as u32 {
            return Err(TransportError::InvalidArgument);
        }
        Ok(Self {
            // issue 0829 — the sentinel LOWERS; it is not resolved here.
            // `NrosRmwQos` is what a C backend receives, and resolving the
            // absence is that backend's job (cyclone answers depth 1, xrce
            // leaves it for the Agent). Folding it to a concrete value on this
            // side would hand every C backend the same answer and make the
            // per-backend resolution unreachable.
            reliability: match qos.reliability {
                QoSReliabilityPolicy::SystemDefault => {
                    generated::NROS_RMW_RELIABILITY_SYSTEM_DEFAULT as u8
                }
                QoSReliabilityPolicy::BestEffort => {
                    generated::NROS_RMW_RELIABILITY_BEST_EFFORT as u8
                }
                QoSReliabilityPolicy::Reliable => generated::NROS_RMW_RELIABILITY_RELIABLE as u8,
                // A read-back sentinel crossing back DOWN. `validate_against`
                // refuses it as a request, so the only profile that reaches
                // here carrying it is one the runtime built for a read-back
                // OUT-parameter — which is exactly where it has to be legal.
                QoSReliabilityPolicy::Unknown => generated::NROS_RMW_RELIABILITY_UNKNOWN as u8,
                // issue 1973 — lowers faithfully; `CffiSession`'s create paths
                // resolve it BEFORE this lowering, so a backend's create slot
                // never receives it.
                QoSReliabilityPolicy::BestAvailable => {
                    generated::NROS_RMW_RELIABILITY_BEST_AVAILABLE as u8
                }
            },
            durability: match qos.durability {
                QoSDurabilityPolicy::SystemDefault => {
                    generated::NROS_RMW_DURABILITY_SYSTEM_DEFAULT as u8
                }
                QoSDurabilityPolicy::Volatile => generated::NROS_RMW_DURABILITY_VOLATILE as u8,
                QoSDurabilityPolicy::TransientLocal => {
                    generated::NROS_RMW_DURABILITY_TRANSIENT_LOCAL as u8
                }
                QoSDurabilityPolicy::Unknown => generated::NROS_RMW_DURABILITY_UNKNOWN as u8,
                QoSDurabilityPolicy::BestAvailable => {
                    generated::NROS_RMW_DURABILITY_BEST_AVAILABLE as u8
                }
            },
            history: match qos.history {
                QoSHistoryPolicy::SystemDefault => generated::NROS_RMW_HISTORY_SYSTEM_DEFAULT as u8,
                QoSHistoryPolicy::KeepLast => generated::NROS_RMW_HISTORY_KEEP_LAST as u8,
                QoSHistoryPolicy::KeepAll => generated::NROS_RMW_HISTORY_KEEP_ALL as u8,
                QoSHistoryPolicy::Unknown => generated::NROS_RMW_HISTORY_UNKNOWN as u8,
            },
            liveliness_kind: qos.liveliness_kind as u8,
            depth: qos.depth as u16,
            _reserved0: 0,
            deadline_ms: qos.deadline_ms,
            lifespan_ms: qos.lifespan_ms,
            liveliness_lease_ms: qos.liveliness_lease_ms,
            avoid_ros_namespace_conventions: qos.avoid_ros_namespace_conventions as u8,
            _reserved1: [0; 3],
        })
    }
}

/// The inverse of [`TryFrom<QoSProfile> for NrosRmwQos`] — what a C backend
/// ANSWERED, back in the vocabulary a Rust caller reasons in.
///
/// Infallible on purpose, and the reason is the `_ =>` arms: this reads a
/// value a BACKEND wrote, and a backend that writes a discriminant this ABI
/// does not define has told us nothing about that policy. `Unknown` is exactly
/// that statement, so an unrecognised value degrades to "I cannot say" rather
/// than to a confident wrong policy or to an error that would discard the four
/// fields that WERE readable. `depth` widens (`u16` -> `u32`) and cannot lose.
pub fn qos_from_c(q: &NrosRmwQos) -> QoSProfile {
    QoSProfile {
        reliability: match q.reliability as i32 {
            NROS_RMW_RELIABILITY_SYSTEM_DEFAULT => QoSReliabilityPolicy::SystemDefault,
            NROS_RMW_RELIABILITY_RELIABLE => QoSReliabilityPolicy::Reliable,
            NROS_RMW_RELIABILITY_BEST_EFFORT => QoSReliabilityPolicy::BestEffort,
            generated::NROS_RMW_RELIABILITY_BEST_AVAILABLE => QoSReliabilityPolicy::BestAvailable,
            _ => QoSReliabilityPolicy::Unknown,
        },
        durability: match q.durability as i32 {
            generated::NROS_RMW_DURABILITY_SYSTEM_DEFAULT => QoSDurabilityPolicy::SystemDefault,
            generated::NROS_RMW_DURABILITY_VOLATILE => QoSDurabilityPolicy::Volatile,
            generated::NROS_RMW_DURABILITY_TRANSIENT_LOCAL => QoSDurabilityPolicy::TransientLocal,
            generated::NROS_RMW_DURABILITY_BEST_AVAILABLE => QoSDurabilityPolicy::BestAvailable,
            _ => QoSDurabilityPolicy::Unknown,
        },
        history: match q.history as i32 {
            generated::NROS_RMW_HISTORY_SYSTEM_DEFAULT => QoSHistoryPolicy::SystemDefault,
            generated::NROS_RMW_HISTORY_KEEP_LAST => QoSHistoryPolicy::KeepLast,
            generated::NROS_RMW_HISTORY_KEEP_ALL => QoSHistoryPolicy::KeepAll,
            _ => QoSHistoryPolicy::Unknown,
        },
        liveliness_kind: match u32::from(q.liveliness_kind) {
            generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_SYSTEM_DEFAULT => {
                QoSLivelinessPolicy::None
            }
            generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_AUTOMATIC => {
                QoSLivelinessPolicy::Automatic
            }
            generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_MANUAL_BY_NODE => {
                QoSLivelinessPolicy::ManualByNode
            }
            generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_MANUAL_BY_TOPIC => {
                QoSLivelinessPolicy::ManualByTopic
            }
            generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_BEST_AVAILABLE => {
                QoSLivelinessPolicy::BestAvailable
            }
            _ => QoSLivelinessPolicy::Unknown,
        },
        depth: u32::from(q.depth),
        deadline_ms: q.deadline_ms,
        lifespan_ms: q.lifespan_ms,
        liveliness_lease_ms: q.liveliness_lease_ms,
        avoid_ros_namespace_conventions: q.avoid_ros_namespace_conventions != 0,
        // Not a DDS policy and not on the C QoS struct — a publisher-side
        // transport hint (issue 0145). Nothing negotiates it, so a read-back
        // has nothing to say about it and `false` is the struct's own default,
        // not an answer.
        tx_express: false,
    }
}

// ============================================================================
// Phase 108 / RFC-0054 — status-event types (defined in `generated`)
// ============================================================================
//
// `rmw_event_type_t` is a module-consts alias (bindgen
// `--default-enum-style=moduleconsts`), not a Rust enum, so the retired
// `From` impls between it and `nros_rmw::EventKind` become plain functions.

/// Compat alias for the generated `rmw_event_type_t::Type`
/// (C-`unsigned`-sized event-kind discriminant).
pub type NrosRmwEventKind = rmw_event_type_t::Type;
/// Compat alias for the generated `rmw_liveliness_changed_status_t`.
pub type NrosRmwLivelinessChangedStatus = rmw_liveliness_changed_status_t;
/// Compat alias for the generated `rmw_count_status_t`.
pub type NrosRmwCountStatus = rmw_count_status_t;
/// Compat alias for the generated `rmw_event_payload_t` union.
pub type NrosRmwEventPayload = rmw_event_payload_t;
/// Compat alias for the generated `rmw_status_event_callback_t`
/// (nullable — `Option`-wrapped fn pointer, per C ABI).
pub type NrosRmwEventCallback = rmw_status_event_callback_t;

/// Convert a trait-level [`nros_rmw::EventKind`] to the C ABI discriminant.
/// Replaces the retired `From<nros_rmw::EventKind> for NrosRmwEventKind`.
pub fn event_kind_to_c(k: nros_rmw::EventKind) -> NrosRmwEventKind {
    use nros_rmw::EventKind as K;
    use rmw_event_type_t as C;
    match k {
        K::LivelinessChanged => C::NROS_RMW_EVENT_LIVELINESS_CHANGED,
        K::RequestedDeadlineMissed => C::NROS_RMW_EVENT_REQUESTED_DEADLINE_MISSED,
        K::MessageLost => C::NROS_RMW_EVENT_MESSAGE_LOST,
        K::LivelinessLost => C::NROS_RMW_EVENT_LIVELINESS_LOST,
        K::OfferedDeadlineMissed => C::NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED,
        K::PublicationMatched => C::NROS_RMW_EVENT_PUBLICATION_MATCHED,
        K::SubscriptionMatched => C::NROS_RMW_EVENT_SUBSCRIPTION_MATCHED,
        K::PublisherIncompatibleType => C::NROS_RMW_EVENT_PUBLISHER_INCOMPATIBLE_TYPE,
        K::SubscriptionIncompatibleType => C::NROS_RMW_EVENT_SUBSCRIPTION_INCOMPATIBLE_TYPE,
        K::OfferedIncompatibleQos => C::NROS_RMW_EVENT_OFFERED_INCOMPATIBLE_QOS,
        K::RequestedIncompatibleQos => C::NROS_RMW_EVENT_REQUESTED_INCOMPATIBLE_QOS,
        // unreachable for now (#[non_exhaustive])
        _ => C::NROS_RMW_EVENT_MESSAGE_LOST,
    }
}

/// Convert a C ABI event-kind discriminant to the trait-level
/// [`nros_rmw::EventKind`]. Replaces the retired
/// `From<NrosRmwEventKind> for nros_rmw::EventKind`. Unknown values map to
/// `MessageLost`, mirroring the forward direction's fallback.
pub fn event_kind_from_c(k: NrosRmwEventKind) -> nros_rmw::EventKind {
    use nros_rmw::EventKind as K;
    use rmw_event_type_t as C;
    match k {
        C::NROS_RMW_EVENT_LIVELINESS_CHANGED => K::LivelinessChanged,
        C::NROS_RMW_EVENT_REQUESTED_DEADLINE_MISSED => K::RequestedDeadlineMissed,
        C::NROS_RMW_EVENT_MESSAGE_LOST => K::MessageLost,
        C::NROS_RMW_EVENT_LIVELINESS_LOST => K::LivelinessLost,
        C::NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED => K::OfferedDeadlineMissed,
        C::NROS_RMW_EVENT_PUBLICATION_MATCHED => K::PublicationMatched,
        C::NROS_RMW_EVENT_SUBSCRIPTION_MATCHED => K::SubscriptionMatched,
        C::NROS_RMW_EVENT_PUBLISHER_INCOMPATIBLE_TYPE => K::PublisherIncompatibleType,
        C::NROS_RMW_EVENT_SUBSCRIPTION_INCOMPATIBLE_TYPE => K::SubscriptionIncompatibleType,
        C::NROS_RMW_EVENT_OFFERED_INCOMPATIBLE_QOS => K::OfferedIncompatibleQos,
        C::NROS_RMW_EVENT_REQUESTED_INCOMPATIBLE_QOS => K::RequestedIncompatibleQos,
        _ => K::MessageLost,
    }
}

// ============================================================================
// Issue 1164 — the runtime is the caller of `*_take_event`
// ============================================================================
//
// The status-event surface has two halves in the C ABI and a backend fills
// exactly one of them (`rmw_vtable.h`, "how the three upstream parts map
// here"):
//
//   * `*_event_init` — the backend has a safe context and will CALL you.
//     `rust_adapter` fills this for every Rust backend, so zenoh arrives here.
//   * `*_take_event` — the backend has NOWHERE safe to deliver from, so it
//     buffers nothing and lets the caller drain its counters. cyclonedds fills
//     this one, and `subscriber.cpp` says what it expects of us in as many
//     words: "A caller polls them the way it already polls `has_data`."
//
// Nothing polled them. Both cyclonedds slots were implemented, read real
// `dds_get_*_status` counters, and had no caller anywhere outside the
// backend's own C++ test — so a Cyclone application could not observe a status
// event through either half (issue 1164).
//
// This is that caller. It deliberately does NOT add a second user-facing
// shape: `Subscription::register_event_callback` stays the one way to ask for
// an event, and when the backend leaves `*_event_init` NULL the registration
// is recorded HERE and satisfied by polling `*_take_event` from the entity's
// ordinary data path. That is exactly how zenoh already behaves one layer
// down — its shim fires registered callbacks from `has_data` / `take_serialized`
// and from `publish_raw` — so an application sees the same API and the same
// delivery points on either backend.
//
// **Deadline caveat.** `deadline_ms` is not forwarded on the poll path: there
// is no slot to forward it to. A backend reached this way derives the deadline
// from the entity's QoS (`qos.deadline_ms` at create time), so
// `on_requested_deadline_missed(d)` observes the QoS deadline, not `d`. Ask
// for the deadline in the QoS profile when the backend is a polled one.

/// One status-event callback the runtime holds on the entity's behalf,
/// because the backend filled `*_take_event` instead of `*_event_init`.
///
/// `cb` is the C callback `*_event_init` would have received, unwrapped —
/// a NULL one is refused at registration. Non-`Option` so the fn pointer's
/// niche makes `Option<PolledEventReg>` 16 bytes rather than 24: issue 1972
/// grew the per-entity registry to five kinds, and the entity struct is
/// budgeted against `PUBSUB_STRUCT` in every image's executor arena.
/// `user_ctx` is owned by whoever registered (`nros-node` keeps the boxed
/// closure alive for the entity's lifetime).
#[derive(Clone, Copy)]
struct PolledEventReg {
    cb: unsafe extern "C" fn(NrosRmwEventKind, *const NrosRmwEventPayload, *mut c_void),
    user_ctx: *mut c_void,
}

/// Subscription-side event kinds, in registry-slot order.
const SUB_EVENT_KINDS: [nros_rmw::EventKind; 5] = [
    nros_rmw::EventKind::LivelinessChanged,
    nros_rmw::EventKind::RequestedDeadlineMissed,
    nros_rmw::EventKind::MessageLost,
    // Issue 1972.
    nros_rmw::EventKind::SubscriptionMatched,
    nros_rmw::EventKind::SubscriptionIncompatibleType,
];

/// Publisher-side event kinds, in registry-slot order.
const PUB_EVENT_KINDS: [nros_rmw::EventKind; 4] = [
    nros_rmw::EventKind::LivelinessLost,
    nros_rmw::EventKind::OfferedDeadlineMissed,
    // Issue 1972.
    nros_rmw::EventKind::PublicationMatched,
    nros_rmw::EventKind::PublisherIncompatibleType,
];

/// Registry slot for a subscription-side kind. `None` for a publisher-side
/// kind, which is a caller error rather than an unsupported capability — the
/// backends answer it `INVALID_ARGUMENT` for the same reason.
fn sub_event_slot(kind: nros_rmw::EventKind) -> Option<usize> {
    SUB_EVENT_KINDS.iter().position(|k| *k == kind)
}

/// Registry slot for a publisher-side kind. See [`sub_event_slot`].
fn pub_event_slot(kind: nros_rmw::EventKind) -> Option<usize> {
    PUB_EVENT_KINDS.iter().position(|k| *k == kind)
}

/// THE one answer to "can this backend carry event `kind`?",
/// for every caller behind the C ABI: the per-entity
/// `supports_event` of [`CffiPublisher`] and [`CffiSubscription`] both ask
/// it, so the per-entity answer can never claim a kind the backend-level
/// `event_type_is_supported` slot denies.
///
/// A kind is supported when the backend has an event PATH for its side
/// (`*_event_init` callback or `*_take_event` poll) AND, where
/// the backend fills `event_type_is_supported`, that slot says yes. A NULL
/// `event_type_is_supported` falls back to the path alone — slot
/// granularity, which was the whole answer before the slot existed and is
/// still the honest one for a backend that states nothing per kind.
pub fn backend_event_type_is_supported(vtable: &NrosRmwVtable, kind: nros_rmw::EventKind) -> bool {
    let has_path = if sub_event_slot(kind).is_some() {
        vtable.subscription_event_init.is_some() || vtable.subscription_take_event.is_some()
    } else if pub_event_slot(kind).is_some() {
        vtable.publisher_event_init.is_some() || vtable.publisher_take_event.is_some()
    } else {
        false
    };
    if !has_path {
        return false;
    }
    match vtable.event_type_is_supported {
        // SAFETY: a plain value argument; the slot takes no pointers.
        Some(f) => unsafe { f(event_kind_to_c(kind)) },
        None => true,
    }
}

/// A payload union with no member selected yet. The backend writes one of the
/// two members before setting `taken`; we never read it unless it did.
fn empty_event_payload() -> NrosRmwEventPayload {
    NrosRmwEventPayload {
        count: NrosRmwCountStatus {
            total_count: 0,
            total_count_change: 0,
        },
    }
}

// ============================================================================
// Registration
// ============================================================================
//
// Phase 104.B.2 — named registry replaces the singleton vtable.
// Backends register under a stable identifier (`"zenoh"`, `"dds"`,
// `"xrce"`, future `"uorb"`, `"cyclonedds"`); consumers look up
// vtables by name via `nros_rmw_cffi_lookup`. Multiple backends can
// coexist in the same process (bridge nodes).
//
// Capacity comes from the `NROS_RMW_MAX_BACKENDS` build-time env
// var (default 8). See `build.rs`.
//
// Implementation: a fixed-size `[BackendSlot; MAX_BACKENDS]`
// guarded by an atomic length counter. No alloc; `no_std`
// compatible. Slot scan is O(N) for lookup but N is tiny (8 by
// default). Each slot owns its name buffer; `name_ptr` returned
// to consumers points into the slot and stays valid for the
// program's lifetime.

/// Compile-time max number of concurrently registered backends.
/// Set via `NROS_RMW_MAX_BACKENDS` env var at build time
/// (`build.rs`). Default 8.
pub const MAX_BACKENDS: usize = parse_max_backends(env!("NROS_RMW_MAX_BACKENDS"));

/// How many of [`MAX_BACKENDS`] the image DECLARED: its own
/// backends, before the recorder's slot (`recorder-slot`) is added beside
/// them. Equal to `MAX_BACKENDS` in an image that links no recorder.
pub const DECLARED_BACKENDS: usize = parse_max_backends(env!("NROS_RMW_DECLARED_BACKENDS"));

/// Whether this registry reserves a slot for the recording
/// backend, i.e. whether `nros-rmw-metadata` is linked.
pub const RECORDER_SLOT: bool = cfg!(feature = "recorder-slot");

const fn parse_max_backends(s: &str) -> usize {
    parse_env_usize(s, "NROS_RMW_MAX_BACKENDS must be a decimal integer")
}

/// Const decimal parser for build.rs-emitted envs (`MAX_BACKENDS`,
/// `NROS_RMW_SUBSCRIBER_SLOTS`).
pub(crate) const fn parse_env_usize(s: &str, msg: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut acc: usize = 0;
    while i < bytes.len() {
        let d = bytes[i];
        if !d.is_ascii_digit() {
            let _ = msg;
            panic!("nros-rmw-cffi: build-time env must be a decimal integer");
        }
        acc = acc * 10 + (d - b'0') as usize;
        i += 1;
    }
    acc
}

/// Maximum length of a backend name. Names are short ASCII
/// identifiers (`"zenoh"`, `"cyclonedds"`); 32 bytes is generous.
const BACKEND_NAME_MAX: usize = 32;

#[repr(C)]
struct BackendSlot {
    /// Null-terminated UTF-8 backend name. Zero-initialized when
    /// unused (`name[0] == 0`).
    name: [u8; BACKEND_NAME_MAX],
    vtable: *const NrosRmwVtable,
}

impl BackendSlot {
    const fn empty() -> Self {
        Self {
            name: [0u8; BACKEND_NAME_MAX],
            vtable: core::ptr::null(),
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.name[0] == 0
    }

    #[inline]
    fn name_matches(&self, candidate: &[u8]) -> bool {
        if self.is_empty() {
            return false;
        }
        // Compare up to the first NUL or candidate length.
        let mut i = 0usize;
        while i < self.name.len() && i < candidate.len() {
            if self.name[i] == 0 {
                return false; // slot name shorter than candidate
            }
            if self.name[i] != candidate[i] {
                return false;
            }
            i += 1;
        }
        // candidate fully consumed; slot must be NUL at i (same length)
        i == candidate.len() && (i == self.name.len() || self.name[i] == 0)
    }
}

// SAFETY: `BackendSlot::vtable` is a `*const` pointer used in a
// `'static` context; once written it's never freed and the registry
// is guarded by an atomic length counter for publication. Marker
// trait implementations are required so the static array is
// `Sync` across threads.
unsafe impl Sync for BackendSlot {}

/// Fixed-size registry. `slots[0..len]` are live; `slots[len..]`
/// are zero-initialized. `len` is the publication fence.
///
/// `slots` lives in an `UnsafeCell` because we mutate through
/// `&'static REGISTRY`. Safety invariants:
/// * Slot writes happen only inside `nros_rmw_cffi_register_named`,
///   which is documented "call before `Executor::open`" — backend
///   ctors fire pre-main, manual calls precede session creation.
/// * Slot reads via `nros_rmw_cffi_lookup` and `get_vtable` happen
///   after `Executor::open`, well after registration completes.
/// * The atomic `len` provides the release-acquire fence so any
///   reader that sees `len = N` also sees the populated slot
///   contents for indices `< N`.
#[doc(hidden)]
pub struct Registry {
    slots: core::cell::UnsafeCell<[BackendSlot; MAX_BACKENDS]>,
    len: portable_atomic::AtomicUsize,
}

impl Registry {
    #[doc(hidden)]
    pub const fn new() -> Self {
        let slots = {
            #[allow(clippy::declare_interior_mutable_const)]
            const E: BackendSlot = BackendSlot::empty();
            [E; MAX_BACKENDS]
        };
        Self {
            slots: core::cell::UnsafeCell::new(slots),
            len: portable_atomic::AtomicUsize::new(0),
        }
    }

    /// Borrow slot `i` immutably. Caller must guarantee
    /// `i < self.len.load(Acquire)`.
    #[inline]
    unsafe fn slot(&self, i: usize) -> &BackendSlot {
        // SAFETY: registry protocol guarantees slot stability once
        // published via the atomic len fence.
        unsafe { &(*self.slots.get())[i] }
    }

    /// Borrow slot `i` mutably. Caller must guarantee exclusive
    /// access — either pre-publication (idx > current `len`) or
    /// during an idempotent overwrite of an already-registered name.
    #[inline]
    #[allow(clippy::mut_from_ref)]
    unsafe fn slot_mut(&self, i: usize) -> &mut BackendSlot {
        // SAFETY: see Registry doc — writer-side discipline.
        unsafe { &mut (*self.slots.get())[i] }
    }
}

// SAFETY: see `Registry` doc-comment on the mutation protocol.
unsafe impl Sync for Registry {}

// Phase 241.D3-rev — `REGISTRY` is DEFINED once in this rlib (plain
// `#[no_mangle]`). The single-runtime model puts exactly one Rust staticlib in any
// link (the umbrella `nros-c` / `nros-cpp` bundles the backend as an rlib), so the
// cffi rlib appears once and one strong definition is correct everywhere: pure-Rust
// firmware, the NuttX build-std ELF, and the umbrella C/C++ staticlib alike. This
// supersedes the slice-4 `external-registry`/provider split, which existed only
// because the C/C++ link used to carry multiple Rust staticlibs.
#[unsafe(no_mangle)]
static REGISTRY: Registry = Registry::new();

/// The single process-wide backend registry.
#[inline]
fn registry() -> &'static Registry {
    &REGISTRY
}

// ============================================================================
// Rust-adapter MessageInfo side channel
// ============================================================================
//
// The stable C subscriber ABI returns only a `(payload, len)` pair from
// `take_serialized`. Rust backends can produce `MessageInfo`, so the generic
// Rust->C adapter stores that metadata keyed by the backend handle pointer
// immediately before returning the payload length. The Rust CFFI subscriber
// consumes it after the vtable call. Pure C/C++ backends never write this table
// and keep the documented `None` metadata behavior.

/// Issue 0271 — build-time configurable via `NROS_RMW_MESSAGE_INFO_SLOTS`
/// (default 64). Under-sizing costs metadata, not correctness: a subscriber
/// that finds no free slot reads back `None` for `MessageInfo`, which is the
/// documented behaviour for backends that never populate the table at all.
const MESSAGE_INFO_SLOTS: usize = crate::parse_env_usize(
    env!("NROS_RMW_MESSAGE_INFO_SLOTS"),
    "NROS_RMW_MESSAGE_INFO_SLOTS must be a decimal integer",
);

struct MessageInfoSlot {
    key: portable_atomic::AtomicUsize,
    valid: portable_atomic::AtomicBool,
    /// Issue 1942 — for a SERVICE key, which [`ServiceRequestInfo`] fields
    /// `info` carries (`SERVICE_INFO_HAS_*`). Zero for a subscription. Sits in
    /// the padding `valid` already leaves before `info`, so the slot — whose
    /// width is issue 0271's footprint concern — does not grow.
    service_presence: portable_atomic::AtomicU8,
    info: UnsafeCell<MessageInfo>,
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    validate_requested: portable_atomic::AtomicBool,
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    integrity_valid: portable_atomic::AtomicBool,
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    integrity: UnsafeCell<nros_rmw::IntegrityStatus>,
    // GitHub #7383 -- a Rust backend's refused frame, handed over the same
    // way as `integrity`: the take reports `taken` with no bytes and this
    // says why.
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    refusal_valid: portable_atomic::AtomicBool,
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    refusal: UnsafeCell<Option<nros_rmw::companion::FrameFault>>,
}

impl MessageInfoSlot {
    const fn empty() -> Self {
        Self {
            key: portable_atomic::AtomicUsize::new(0),
            valid: portable_atomic::AtomicBool::new(false),
            service_presence: portable_atomic::AtomicU8::new(0),
            info: UnsafeCell::new(MessageInfo::new()),
            #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
            validate_requested: portable_atomic::AtomicBool::new(false),
            #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
            integrity_valid: portable_atomic::AtomicBool::new(false),
            #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
            integrity: UnsafeCell::new(nros_rmw::IntegrityStatus {
                gap: 0,
                duplicate: false,
                crc_valid: None,
                publisher_changed: false,
                age_ms: None,
                ahead_ms: 0,
                late: false,
            }),
            #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
            refusal_valid: portable_atomic::AtomicBool::new(false),
            #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
            refusal: UnsafeCell::new(None),
        }
    }
}

// SAFETY: each slot is published by `key` and `valid` atomics. Writers store
// `info` before setting `valid = true` with Release ordering; readers take
// `valid` with AcqRel before copying the `MessageInfo`.
unsafe impl Sync for MessageInfoSlot {}

// issue 0739 — deliberately NOT annotated with a `// nros-pool:` formula.
// `MessageInfoSlot`'s width depends on cfg (`alloc` + `safety-e2e` add three
// more fields), so any constant here would be right for one build and wrong for
// the rest. Issue 0271 measured 3,584 bytes at 64 slots in ITS configuration;
// stating that as the cost would be the fabrication the inventory exists to
// avoid. The knob still appears in the table with its default — the table says
// "no byte figure", which is true, rather than implying it is free.
static MESSAGE_INFO_TABLE: [MessageInfoSlot; MESSAGE_INFO_SLOTS] = {
    #[allow(clippy::declare_interior_mutable_const)]
    const E: MessageInfoSlot = MessageInfoSlot::empty();
    [E; MESSAGE_INFO_SLOTS]
};

fn lookup_message_info_slot(key: usize) -> Option<&'static MessageInfoSlot> {
    if key == 0 {
        return None;
    }
    MESSAGE_INFO_TABLE
        .iter()
        .find(|slot| slot.key.load(Ordering::Acquire) == key)
}

#[cfg(feature = "alloc")]
fn get_or_insert_message_info_slot(key: usize) -> Option<&'static MessageInfoSlot> {
    if key == 0 {
        return None;
    }
    for slot in &MESSAGE_INFO_TABLE {
        let current = slot.key.load(Ordering::Acquire);
        if current == key {
            return Some(slot);
        }
        if current == 0
            && slot
                .key
                .compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return Some(slot);
        }
    }
    None
}

#[cfg(feature = "alloc")]
pub(crate) fn store_cffi_message_info(key: usize, info: Option<MessageInfo>) {
    let Some(slot) = get_or_insert_message_info_slot(key) else {
        return;
    };
    match info {
        Some(info) => {
            // SAFETY: this slot is keyed to one subscriber backend handle. The
            // executor owns each subscriber mutably while receiving, so writes
            // for the same key are serialized.
            unsafe {
                *slot.info.get() = info;
            }
            slot.valid.store(true, Ordering::Release);
        }
        None => slot.valid.store(false, Ordering::Release),
    }
}

fn take_cffi_message_info(key: usize) -> Option<MessageInfo> {
    let slot = lookup_message_info_slot(key)?;
    if !slot.valid.swap(false, Ordering::AcqRel) {
        return None;
    }
    // SAFETY: `valid.swap(false)` gives this reader exclusive consumption of the
    // last stored `MessageInfo` for this key.
    Some(unsafe { *slot.info.get() })
}

// Issue 1942 — the SERVICE half of the side channel.
//
// The C `take_request` slot carries only the reply-correlation token, so a
// Rust backend's per-request [`ServiceRequestInfo`] crosses the adapter the way
// its subscription `MessageInfo` does: stored by the adapter, keyed by the
// service's backend handle, right before the take returns, and taken by
// `CffiService` right after. It reuses the subscription table rather than
// adding a second pool (and a second knob): the keys are handle pointers, so a
// service and a subscription never share one, and
// `NROS_RMW_MESSAGE_INFO_SLOTS` now bounds both — a slot found full costs
// metadata (`NOT_REPORTED`), never correctness, as before.
//
// Encoding, lossless: the timestamps go in their `MessageInfo` namesakes, the
// client sequence number in `publication_sequence_number`, the 16-byte writer
// GUID in the first 16 bytes of `publisher_gid`, and which fields are PRESENT
// in `service_presence`, so an absent field reads back `None` and never as a
// zero.

const SERVICE_INFO_HAS_SOURCE: u8 = 1 << 0;
const SERVICE_INFO_HAS_RECEIVED: u8 = 1 << 1;
const SERVICE_INFO_HAS_REQUEST_ID: u8 = 1 << 2;

#[cfg(feature = "alloc")]
pub(crate) fn store_cffi_service_info(key: usize, info: ServiceRequestInfo) {
    if !info.is_reported() {
        // Nothing to say: invalidate what an earlier request left, and do not
        // claim a slot for a backend that never reports.
        if let Some(slot) = lookup_message_info_slot(key) {
            slot.valid.store(false, Ordering::Release);
        }
        return;
    }
    let Some(slot) = get_or_insert_message_info_slot(key) else {
        return;
    };
    let mut packed = MessageInfo::new();
    let mut presence = 0u8;
    if let Some(ts) = info.source_timestamp {
        packed.set_source_timestamp(ts);
        presence |= SERVICE_INFO_HAS_SOURCE;
    }
    if let Some(ts) = info.received_timestamp {
        packed.set_received_timestamp(ts);
        presence |= SERVICE_INFO_HAS_RECEIVED;
    }
    if let Some(id) = info.request_id {
        packed.set_publication_sequence_number(id.sequence_number);
        packed.set_publisher_gid(nros_rmw::pad_publisher_gid(&id.writer_guid));
        presence |= SERVICE_INFO_HAS_REQUEST_ID;
    }
    // SAFETY: keyed to one service backend handle, which the executor owns
    // mutably while taking — the same serialisation `store_cffi_message_info`
    // relies on.
    unsafe {
        *slot.info.get() = packed;
    }
    slot.service_presence.store(presence, Ordering::Relaxed);
    slot.valid.store(true, Ordering::Release);
}

fn take_cffi_service_info(key: usize) -> ServiceRequestInfo {
    let Some(slot) = lookup_message_info_slot(key) else {
        return ServiceRequestInfo::NOT_REPORTED;
    };
    if !slot.valid.swap(false, Ordering::AcqRel) {
        return ServiceRequestInfo::NOT_REPORTED;
    }
    let presence = slot.service_presence.load(Ordering::Relaxed);
    // SAFETY: `valid.swap(false)` gives this reader exclusive consumption.
    let packed = unsafe { *slot.info.get() };
    let mut writer_guid = [0u8; REQUEST_WRITER_GUID_SIZE];
    writer_guid.copy_from_slice(&packed.publisher_gid()[..REQUEST_WRITER_GUID_SIZE]);
    ServiceRequestInfo {
        source_timestamp: (presence & SERVICE_INFO_HAS_SOURCE != 0)
            .then(|| packed.source_timestamp()),
        received_timestamp: (presence & SERVICE_INFO_HAS_RECEIVED != 0)
            .then(|| packed.received_timestamp()),
        request_id: (presence & SERVICE_INFO_HAS_REQUEST_ID != 0).then(|| RequestId {
            writer_guid,
            sequence_number: packed.publication_sequence_number(),
        }),
    }
}

#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
fn request_cffi_integrity_status(key: usize) {
    let Some(slot) = get_or_insert_message_info_slot(key) else {
        return;
    };
    slot.integrity_valid.store(false, Ordering::Release);
    slot.validate_requested.store(true, Ordering::Release);
}

#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
pub(crate) fn take_cffi_integrity_request(key: usize) -> bool {
    lookup_message_info_slot(key)
        .map(|slot| slot.validate_requested.swap(false, Ordering::AcqRel))
        .unwrap_or(false)
}

#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
pub(crate) fn store_cffi_integrity_status(key: usize, status: nros_rmw::IntegrityStatus) {
    let Some(slot) = get_or_insert_message_info_slot(key) else {
        return;
    };
    // SAFETY: integrity status follows the same per-subscriber handoff as
    // `info`; the CFFI subscriber owns receive calls mutably for this key.
    unsafe {
        *slot.integrity.get() = status;
    }
    slot.integrity_valid.store(true, Ordering::Release);
}

#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
fn take_cffi_integrity_status(key: usize) -> Option<nros_rmw::IntegrityStatus> {
    let slot = lookup_message_info_slot(key)?;
    if !slot.integrity_valid.swap(false, Ordering::AcqRel) {
        return None;
    }
    Some(unsafe { *slot.integrity.get() })
}

/// GitHub #7383 -- record that the take just answered for `key` refused a
/// frame, and why.
#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
pub(crate) fn store_cffi_refusal(key: usize, fault: nros_rmw::companion::FrameFault) {
    let Some(slot) = get_or_insert_message_info_slot(key) else {
        return;
    };
    // SAFETY: same per-subscriber handoff as `store_cffi_integrity_status`.
    unsafe {
        *slot.refusal.get() = Some(fault);
    }
    slot.refusal_valid.store(true, Ordering::Release);
}

#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
fn take_cffi_refusal(key: usize) -> Option<nros_rmw::companion::FrameFault> {
    let slot = lookup_message_info_slot(key)?;
    if !slot.refusal_valid.swap(false, Ordering::AcqRel) {
        return None;
    }
    unsafe { *slot.refusal.get() }
}

fn clear_cffi_message_info(key: usize) {
    let Some(slot) = lookup_message_info_slot(key) else {
        return;
    };
    slot.valid.store(false, Ordering::Release);
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    {
        slot.validate_requested.store(false, Ordering::Release);
        slot.integrity_valid.store(false, Ordering::Release);
        slot.refusal_valid.store(false, Ordering::Release);
    }
    slot.key.store(0, Ordering::Release);
}

/// Issue 0332 — a vtable slot the runtime `.expect()`s on the hot path is
/// mandatory: a `None` there is a panic mid-spin, on a no_std target, the worst
/// place to discover an incomplete backend. Returns the name of the first
/// missing slot so registration can reject such a vtable loudly and early.
///
/// Issue 0349 — the list is CORE TRANSPORT only. It originally also required
/// `publisher_event_init`, `subscription_event_init` and
/// `publisher_assert_liveliness` (then `register_*_event` / ~~`assert_publisher_liveliness`~~),
/// which refused the **xrce backend outright**:
/// its vtable NULLs all three deliberately, alongside ~14 other optional
/// capability slots this list correctly never required, so
/// `nros_rmw_xrce_register()` returned INVALID_ARGUMENT and xrce could not
/// register at all.
///
/// Those three are QoS-event and liveliness CAPABILITIES, not transport — and
/// the slots are `Option<fn>` precisely because C nullability encodes "not
/// provided" (RFC-0054). Requiring a slot whose type says it is optional was
/// the contradiction. ~~`assert_publisher_liveliness`~~' own dispatch site had
/// documented "NULL function pointer = backend doesn't support manual
/// liveliness" the whole time, while the code `.expect()`ed it.
///
/// The three now report `TransportError::Unsupported` when used and absent.
/// That is the refinement this function's doc used to defer — the difference
/// between an optional slot and a missing required one is that the optional one
/// has a typed error at the point of use, which is exactly what makes dropping
/// it from this list safe.
fn first_missing_vtable_slot(v: &NrosRmwVtable) -> Option<&'static str> {
    macro_rules! require {
        ($($slot:ident),+ $(,)?) => {
            $( if v.$slot.is_none() { return Some(stringify!($slot)); } )+
        };
    }
    require!(
        create_session,
        destroy_session,
        create_publisher,
        destroy_publisher,
        create_subscription,
        destroy_subscription,
        publish,
        drive_io,
        has_data,
        take,
        create_service,
        destroy_service,
        create_client,
        destroy_client,
        send_response,
        has_request,
        take_request,
    );
    // NOT required (issue 0349) — optional capabilities with a typed
    // `Unsupported` error at the point of use, exactly like the ~14 other
    // nullable slots (`borrow_loaned_message`, `take_loaned_message`, `next_deadline_ms`,
    // `service_server_is_available`, …) this list has always allowed to be NULL:
    //   publisher_event_init, subscription_event_init,
    //   assert_publisher_liveliness
    None
}

/// Register a backend under a stable name. Multiple backends can
/// coexist; consumers select via [`nros_rmw_cffi_lookup`] or the
/// higher-level `Executor::node_builder(...).rmw(...)` path.
///
/// Names must be UTF-8, NUL-terminated, ≤ 31 bytes (excluding NUL).
/// Reserved names today: `"zenoh"`, `"dds"`, `"xrce"`,
/// `"cyclonedds"`, future `"uorb"`. (`"default"` was the implicit name of
/// the unnamed single-argument form, since deleted.)
///
/// Returns:
/// * `NROS_RMW_RET_OK` on success.
/// * `NROS_RMW_RET_INVALID_ARGUMENT` if `name` / `vtable` is
///   NULL, the name is empty, or exceeds 31 bytes.
/// * `NROS_RMW_RET_ERROR` if the registry is full
///   (`MAX_BACKENDS` reached without a matching entry).
///
/// Duplicate registration of the same name overwrites the
/// previous vtable (idempotent for ctor-fires-twice cases).
///
/// # Safety
///
/// * `name` must be a valid NUL-terminated UTF-8 string.
/// * `vtable` must remain valid for the program's lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_rmw_cffi_register_named(
    name: *const core::ffi::c_char,
    vtable: *const NrosRmwVtable,
) -> NrosRmwRet {
    if name.is_null() || vtable.is_null() {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }

    // Issue 0332 — reject an incomplete vtable at registration rather than
    // panicking mid-spin. SAFETY: `vtable` is non-null (checked) and the caller
    // guarantees it is valid for the program's lifetime (see `# Safety`).
    if let Some(missing) = first_missing_vtable_slot(unsafe { &*vtable }) {
        let _ = missing; // named for debuggers; INVALID_ARGUMENT is the ABI signal
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }

    let name_u8 = name.cast::<u8>();

    // Length-check the input. We scan up to BACKEND_NAME_MAX + 1
    // bytes; anything longer is rejected.
    let mut len = 0usize;
    while len < BACKEND_NAME_MAX {
        let b = unsafe { *name_u8.add(len) };
        if b == 0 {
            break;
        }
        len += 1;
    }
    if len == 0 {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // Must have found a NUL within BACKEND_NAME_MAX.
    if unsafe { *name_u8.add(len) } != 0 {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }

    let name_bytes = unsafe { core::slice::from_raw_parts(name_u8, len) };

    // First pass: look for existing entry with same name → overwrite.
    let current_len = registry().len.load(Ordering::Acquire);
    for i in 0..current_len {
        // SAFETY: i < current_len, indices in bounds.
        let slot = unsafe { registry().slot(i) };
        if slot.name_matches(name_bytes) {
            // SAFETY: writer-side idempotent overwrite. The slot is
            // already published; concurrent readers will see either
            // the old or new vtable consistently, both valid.
            unsafe {
                let slot_mut = registry().slot_mut(i);
                slot_mut.vtable = vtable;
            }
            core::sync::atomic::fence(Ordering::Release);
            return NROS_RMW_RET_OK;
        }
    }

    // No existing entry; append. Reserve a slot via atomic increment.
    let idx = registry().len.fetch_add(1, Ordering::AcqRel);
    if idx >= MAX_BACKENDS {
        // Roll back the increment so subsequent registers don't see a
        // stale `len > MAX_BACKENDS`. (Race window negligible — once
        // we hit capacity, no further append succeeds.)
        registry().len.store(MAX_BACKENDS, Ordering::Release);
        return NROS_RMW_RET_ERROR;
    }

    // SAFETY: idx < MAX_BACKENDS, mutating an as-yet-unpublished slot.
    unsafe {
        let slot = registry().slot_mut(idx);
        slot.name[..len].copy_from_slice(name_bytes);
        slot.name[len] = 0;
        slot.vtable = vtable;
    }
    // Release-fence so concurrent lookups see both the name and the
    // vtable consistently with the updated `len`.
    core::sync::atomic::fence(Ordering::Release);
    NROS_RMW_RET_OK
}

/// Look up a backend's vtable by name. Returns NULL if no backend
/// is registered under `name`.
///
/// # Safety
///
/// * `name` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_rmw_cffi_lookup(
    name: *const core::ffi::c_char,
) -> *const NrosRmwVtable {
    if name.is_null() {
        return core::ptr::null();
    }
    let name_u8 = name.cast::<u8>();
    let mut len = 0usize;
    while len < BACKEND_NAME_MAX {
        if unsafe { *name_u8.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    if len == 0 || len == BACKEND_NAME_MAX {
        return core::ptr::null();
    }
    let name_bytes = unsafe { core::slice::from_raw_parts(name_u8, len) };

    let current_len = registry().len.load(Ordering::Acquire);
    for i in 0..current_len {
        // SAFETY: i < current_len, indices in bounds; publication
        // fence via the atomic-len Acquire load.
        let slot = unsafe { registry().slot(i) };
        if slot.name_matches(name_bytes) {
            return slot.vtable;
        }
    }
    core::ptr::null()
}

/// Diagnostic helper — fills `buf` with pointers to up to `cap`
/// registered backend names. Returns the number of names available
/// (may exceed `cap`). Pointer-valid for the program's lifetime.
///
/// # Safety
///
/// * `buf` must either be NULL (when `cap == 0`) or point at writable
///   memory of at least `cap * sizeof(*const c_char)` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_rmw_cffi_registered_names(
    buf: *mut *const core::ffi::c_char,
    cap: usize,
) -> usize {
    let n = registry().len.load(Ordering::Acquire);
    if !buf.is_null() && cap > 0 {
        let limit = n.min(cap);
        for i in 0..limit {
            // SAFETY: i < limit <= cap, buf capacity guaranteed by caller.
            let slot = unsafe { registry().slot(i) };
            unsafe {
                buf.add(i)
                    .write(slot.name.as_ptr() as *const core::ffi::c_char)
            };
        }
    }
    n
}

/// The name `vtable` was registered under — the first registry slot holding
/// that table — or NULL when it was never registered. The NULL-slot fallback
/// for `get_implementation_identifier` (`CffiSession::implementation_identifier_cstr`).
///
/// Matched by ADDRESS: the registry stores the caller's `&'static` table, so
/// a session opened through any registry path holds the same pointer.
fn registered_name_of(vtable: &'static NrosRmwVtable) -> *const core::ffi::c_char {
    let want = vtable as *const NrosRmwVtable;
    let n = registry().len.load(Ordering::Acquire);
    for i in 0..n {
        // SAFETY: i < n; the len-Acquire load orders the slot read.
        let slot = unsafe { registry().slot(i) };
        if core::ptr::eq(slot.vtable, want) {
            return slot.name.as_ptr().cast();
        }
    }
    core::ptr::null()
}

/// Registry-presence probe. Returns `true` iff at
/// least one backend is registered. Used by `Executor::open` to
/// detect "user forgot to register a backend before opening the
/// session" and fail with a meaningful error.
#[inline]
pub fn backend_registered() -> bool {
    registry().len.load(Ordering::Acquire) > 0
}

/// Phase 104.B — internal access to the registry for the Rust-side
/// adapter. `nros-node`'s ~~`register_active_backend`~~ removal already
/// switched to `backend_registered()` for the presence check; this
/// returns the vtable for any single-backend fast-path callers.
fn default_vtable() -> Option<&'static NrosRmwVtable> {
    let n = registry().len.load(Ordering::Acquire);
    if n == 0 {
        return None;
    }
    // SAFETY: index 0 < n, registry's len-Acquire fence orders the
    // slot read.
    let slot = unsafe { registry().slot(0) };
    if slot.vtable.is_null() {
        return None;
    }
    Some(unsafe { &*slot.vtable })
}

/// Outcome of `resolve_backend`.
pub enum BackendResolution {
    /// Exactly one matching backend; use its vtable.
    Single(&'static NrosRmwVtable),
    /// No backend linked into the binary. Maps to
    /// [`NROS_RMW_RET_NO_BACKEND`].
    NoBackend,
    /// More than one backend linked and no selector given. Maps to
    /// [`NROS_RMW_RET_AMBIGUOUS_BACKEND`].
    Ambiguous,
    /// Selector did not match any registered backend. Maps to
    /// [`NROS_RMW_RET_UNKNOWN_BACKEND`].
    Unknown,
}

/// Selection policy for the single-backend
/// `Executor::open` / `nros::init` path.
///
/// Algorithm:
///
/// 1. If `selector` is `Some(name)` (typically from `$NROS_RMW`),
///    look it up in the registry. Hit → [`BackendResolution::Single`];
///    miss → [`BackendResolution::Unknown`].
/// 2. Otherwise, if exactly one backend is registered, return it.
/// 3. Otherwise, if zero, [`BackendResolution::NoBackend`]; if more
///    than one, [`BackendResolution::Ambiguous`].
///
/// Callers convert the resolution to a [`NrosRmwRet`] via
/// [`backend_resolution_to_ret`].
///
/// Bridge consumers (`Executor::open_multi`) bypass this function and
/// call `nros_rmw_cffi_lookup` per spec instead.
pub fn resolve_backend(selector: Option<&[u8]>) -> BackendResolution {
    let n = registry().len.load(Ordering::Acquire);
    if let Some(name) = selector {
        let mut i = 0usize;
        while i < n {
            // SAFETY: i < n, registry len-Acquire fence orders the read.
            let slot = unsafe { registry().slot(i) };
            if slot.name_matches(name) {
                if slot.vtable.is_null() {
                    return BackendResolution::Unknown;
                }
                return BackendResolution::Single(unsafe { &*slot.vtable });
            }
            i += 1;
        }
        return BackendResolution::Unknown;
    }
    match n {
        0 => BackendResolution::NoBackend,
        1 => default_vtable()
            .map(BackendResolution::Single)
            .unwrap_or(BackendResolution::NoBackend),
        _ => BackendResolution::Ambiguous,
    }
}

/// The implementation identifier (`zenoh`, `cyclonedds`, `xrce`) of the
/// backend a session opened with `selector` would use: the vtable's
/// `get_implementation_identifier` slot, else the name it was registered
/// under. `None` when the selector resolves to no single backend, or the name
/// is not UTF-8.
///
/// The hosted boot resolver asks it before the session opens, to compare
/// `RMW_IMPLEMENTATION` with the image's own backend.
// RFC-0140 D9.
pub fn backend_identifier(selector: Option<&[u8]>) -> Option<&'static str> {
    let BackendResolution::Single(vtable) = resolve_backend(selector) else {
        return None;
    };
    identifier_str(identifier_cstr_of(vtable))
}

/// A vtable's implementation identifier as a C string: its
/// `get_implementation_identifier` slot, else the name it was registered
/// under, else NULL.
fn identifier_cstr_of(vtable: &'static NrosRmwVtable) -> *const core::ffi::c_char {
    match vtable.get_implementation_identifier {
        // SAFETY: a non-NULL fn pointer a registered backend installed; it
        // takes no arguments and returns static storage.
        Some(f) => unsafe { f() },
        None => registered_name_of(vtable),
    }
}

/// An identifier from [`identifier_cstr_of`] as a Rust string; `None` for
/// NULL or a non-UTF-8 one.
fn identifier_str(ptr: *const core::ffi::c_char) -> Option<&'static str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: a static NUL-terminated string -- a backend literal or a
    // registry slot's name, which is never freed or rewritten in place (a
    // re-registration under the same name keeps the name bytes).
    unsafe { core::ffi::CStr::from_ptr(ptr) }.to_str().ok()
}

/// Map a [`BackendResolution`] to its canonical
/// [`NrosRmwRet`]. [`BackendResolution::Single`] is *not* an error and
/// returns [`NROS_RMW_RET_OK`]; callers needing the vtable should
/// pattern-match on the resolution itself.
pub fn backend_resolution_to_ret(res: &BackendResolution) -> NrosRmwRet {
    match res {
        BackendResolution::Single(_) => NROS_RMW_RET_OK,
        BackendResolution::NoBackend => NROS_RMW_RET_NO_BACKEND,
        BackendResolution::Ambiguous => NROS_RMW_RET_AMBIGUOUS_BACKEND,
        BackendResolution::Unknown => NROS_RMW_RET_UNKNOWN_BACKEND,
    }
}

// issue 0331 — `nros_rmw_cffi_set_custom_transport` takes the GENERATED
// `nros_transport_ops_t`, not the hand-written `nros_rmw::NrosTransportOps`.
//
// Under RFC-0054 the C header is the ABI SSoT and Rust consumes the committed
// bindgen output. The export used to take the hand-written Rust mirror while
// `rmw_transport.h` declared the generated type, so the two could drift and a
// C caller's struct layout was only accidentally correct.
//
// The two are still bridged by a `transmute_copy`, because
// `nros_rmw::set_custom_transport` takes the Rust type — but the bridge is
// guarded at COMPILE TIME here, so a drift that used to be silent is a build
// failure.
const _: () = {
    // RFC-0054: the header is the single source of truth.
    assert!(
        core::mem::size_of::<generated::nros_transport_ops_t>()
            == core::mem::size_of::<nros_rmw::NrosTransportOps>(),
        "nros_transport_ops_t and NrosTransportOps must have identical size: \
         the C header is the source of truth; regenerate with scripts/gen-abi-bindings.sh"
    );
    assert!(
        core::mem::align_of::<generated::nros_transport_ops_t>()
            == core::mem::align_of::<nros_rmw::NrosTransportOps>(),
        "nros_transport_ops_t and NrosTransportOps must have identical alignment"
    );
};

// phase-579 W2 (RFC-0139 D3) -- the device port ABI, the Rust half of its
// layout check. The C half is the `NROS_DP_AT` block in
// tests/c_stubs/abi_layout_check.c and states the SAME offsets in the same
// terms (pointer size, `i64` alignment), so a field moved in the header alone
// fails there (and `check-abi-bindings` finds the bindings stale), and a field
// moved in the generated bindings alone fails here. Every offset is pinned, not
// only the size: two fields of one width swapped keep the size.
const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    const P: usize = size_of::<*const core::ffi::c_void>();
    const I64: usize = align_of::<i64>();
    const fn up(x: usize, a: usize) -> usize {
        x.div_ceil(a) * a
    }
    const RES: usize = up(3 * P, I64);
    const OPS: usize = up(8, P);

    assert!(size_of::<generated::nros_device_ret_t>() == 4);

    assert!(offset_of!(generated::nros_completion_t, _slot) == 0);
    assert!(size_of::<generated::nros_completion_t>() == P);

    assert!(offset_of!(generated::nros_device_buffer_t, data) == 0);
    assert!(offset_of!(generated::nros_device_buffer_t, size) == P);
    assert!(size_of::<generated::nros_device_buffer_t>() == 2 * P);

    assert!(offset_of!(generated::nros_device_job_t, op) == 0);
    assert!(offset_of!(generated::nros_device_job_t, input) == P);
    assert!(offset_of!(generated::nros_device_job_t, output) == 3 * P);
    assert!(size_of::<generated::nros_device_job_t>() == 5 * P);

    assert!(offset_of!(generated::nros_device_result_t, output) == 0);
    assert!(offset_of!(generated::nros_device_result_t, length) == 2 * P);
    assert!(offset_of!(generated::nros_device_result_t, captured_at_ns) == RES);
    assert!(offset_of!(generated::nros_device_result_t, captured_stamp_ns) == RES + 8);
    assert!(offset_of!(generated::nros_device_result_t, status) == RES + 16);
    assert!(offset_of!(generated::nros_device_result_t, _reserved) == RES + 20);
    assert!(
        size_of::<generated::nros_device_result_t>() == up(RES + 24, if I64 > P { I64 } else { P })
    );

    assert!(offset_of!(generated::nros_worker_port_ops_t, abi_version) == 0);
    assert!(offset_of!(generated::nros_worker_port_ops_t, _reserved) == 4);
    assert!(offset_of!(generated::nros_worker_port_ops_t, user_data) == OPS);
    assert!(offset_of!(generated::nros_worker_port_ops_t, submit) == OPS + P);
    assert!(offset_of!(generated::nros_worker_port_ops_t, take) == OPS + 2 * P);
    assert!(offset_of!(generated::nros_worker_port_ops_t, cancel) == OPS + 3 * P);
    assert!(size_of::<generated::nros_worker_port_ops_t>() == OPS + 4 * P);

    assert!(offset_of!(generated::nros_source_port_ops_t, abi_version) == 0);
    assert!(offset_of!(generated::nros_source_port_ops_t, _reserved) == 4);
    assert!(offset_of!(generated::nros_source_port_ops_t, user_data) == OPS);
    assert!(offset_of!(generated::nros_source_port_ops_t, start) == OPS + P);
    assert!(offset_of!(generated::nros_source_port_ops_t, take) == OPS + 2 * P);
    assert!(offset_of!(generated::nros_source_port_ops_t, stop) == OPS + 3 * P);
    assert!(size_of::<generated::nros_source_port_ops_t>() == OPS + 4 * P);
};

/// C entry point for installing a custom transport.
///
/// Mirrors the Rust-side `nros_rmw::set_custom_transport(Some(...))`
/// (or `None` when `ops == NULL`) but returns the canonical
/// `rmw_ret_t` codes so non-Rust consumers don't have to
/// reach into nros-c's higher-level error enum.
///
/// The struct's contents are copied internally; the caller may
/// stack-allocate. Pass `NULL` to clear the slot.
///
/// # Safety
///
/// `ops` must either be `NULL` or point at a valid
/// `nros_transport_ops_t` whose four fn pointers stay live for the
/// lifetime of the registration (i.e. until a subsequent
/// `nros_rmw_cffi_set_custom_transport(NULL)` or a replacement
/// install).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_rmw_cffi_set_custom_transport(
    ops: *const generated::nros_transport_ops_t,
) -> NrosRmwRet {
    if ops.is_null() {
        // Clear: ignore any error (None is always accepted).
        let _ = unsafe { nros_rmw::set_custom_transport(None) };
        return NROS_RMW_RET_OK;
    }
    // SAFETY: caller guarantees `ops` is valid for one read.
    let src = unsafe { &*ops };

    // issue 0331 — the generated type's fn-pointer slots are `Option<fn>`
    // (C nullability); `NrosTransportOps`' are plain `fn`. The two are
    // layout-identical via the null-pointer optimization, so a NULL slot
    // transmutes into a `fn` that is UB the moment the runtime calls it.
    // Taking the hand-written Rust type at this boundary made that
    // unrepresentable-looking but not unreachable — a C caller could always
    // pass NULL. Reject it here, before the copy.
    if src.open.is_none() || src.close.is_none() || src.write.is_none() || src.read.is_none() {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }

    // SAFETY: layout equivalence of the two representations is asserted
    // above, and every fn slot is non-NULL per the check just made, so this
    // reinterpretation can neither silently mismatch nor produce a null `fn`.
    let copy: nros_rmw::NrosTransportOps = unsafe { core::mem::transmute_copy(src) };
    match unsafe { nros_rmw::set_custom_transport(Some(copy)) } {
        Ok(()) => NROS_RMW_RET_OK,
        Err(e) => ret_from_error(&e),
    }
}

/// The UNNAMED open's answer to "which backend?" — issue 1050 defect (3).
///
/// This used to be `default_vtable()`, i.e. **registry slot 0**, described as a
/// single-backend fast path. It is not a fast path when two backends are
/// registered: it is a silent choice, and on a hosted target nobody makes it.
/// A Rust backend compiled into `libnros_cpp.a` registers from its
/// `.init_array` ctor, before `main`, and therefore before the image's own
/// generated `nros_app_register_backends()` runs — so slot 0 goes to whichever
/// backend the ARCHIVE happens to carry, not to the one the image declared. A
/// PX4 module declaring `BACKENDS uorb` opened zenoh that way.
///
/// `resolve_backend(None)` is the policy phase-128.A.3 already wrote for this
/// exact question, and `Executor::open_in` has consulted it since. It did not
/// reach here, so the tree carried TWO answers to one question and only one of
/// them refused an ambiguous registry — which is why the C++ surface was safe
/// and the C surface (`nros::internals::open_session` → [`CffiRmw::open`]) was
/// not. There is one answer now.
///
/// `InvalidConfig`, not `InvalidArgument`, for the ambiguous case: nothing has
/// been connected at this point, and reporting an unresolvable selection as a
/// transport failure is what sent issue 1050 looking for a missing router. The
/// empty-registry case keeps `InvalidArgument`, which is what it always
/// answered.
fn get_vtable() -> Result<&'static NrosRmwVtable, TransportError> {
    match resolve_backend(None) {
        BackendResolution::Single(vtable) => Ok(vtable),
        BackendResolution::Ambiguous => {
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_cffi"),
                "more than one RMW backend is registered and this open named \
                 none; select one (hosted: $NROS_RMW=<name>; embedded: the \
                 baked NROS_ENTRY_RMW rung), or open per-backend sessions"
            );
            Err(TransportError::InvalidConfig)
        }
        // `Unknown` is unreachable for a `None` selector; it collapses with
        // `NoBackend` rather than growing an arm that cannot be observed.
        BackendResolution::NoBackend | BackendResolution::Unknown => {
            Err(TransportError::InvalidArgument)
        }
    }
}

// ============================================================================
// Helper: null-terminated string on the stack
// ============================================================================

/// Write a Rust `&str` as a null-terminated byte sequence into a fixed buffer.
/// Returns a pointer to the buffer start (as C `char*`, matching the
/// generated ABI's string parameters).
fn to_c_str<const N: usize>(s: &str, buf: &mut [u8; N]) -> *const core::ffi::c_char {
    let len = s.len().min(N - 1);
    buf[..len].copy_from_slice(&s.as_bytes()[..len]);
    buf[len] = 0;
    buf.as_ptr().cast()
}

/// Inverse of [`to_c_str`] — read a null-terminated byte buffer back
/// as a `&str`, stopping at the first NUL byte. Used by the
/// `topic_name()` / `type_name()` / `node_name()` accessors on the
/// `Cffi*` types so callers can introspect without round-tripping
/// through the vtable. Phase 102.5.
fn cstr_buf_to_str<const N: usize>(buf: &[u8; N]) -> &str {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(N);
    // The buffers are written via `to_c_str` from a `&str`, so the
    // bytes between [..len] are guaranteed valid UTF-8. `from_utf8`
    // handles the (impossible) corruption case by returning empty.
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

// ============================================================================
// Node table (phase-376 W5/B1)
// ============================================================================
//
// A SIDE table, not a field on `CffiSession`, for the same reason
// `MESSAGE_INFO_TABLE` above is one: the session's size is an ABI surface. It
// is what every C and C++ `_opaque` buffer is sized from, through a build-time
// probe that has to agree across every coordinate, and the guards that catch a
// disagreement are compile-time asserts in `nros-c` (issue 0472). Per-node
// bookkeeping is runtime state, not part of the session's shape — putting four
// name buffers inside the session grew `_opaque` by ~544 bytes in every C
// consumer and tripped those guards, which is the machinery working correctly
// and saying "this does not belong here".

/// Distinct `(session, name, namespace)` triples the shim tracks. Raise with
/// `NROS_RMW_MAX_NODES`; the default mirrors the executor's `MAX_NODES`.
pub const MAX_NODES: usize = parse_env_usize(
    env!("NROS_RMW_MAX_NODES"),
    "NROS_RMW_MAX_NODES must be a decimal integer",
);

struct NodeSlot {
    /// The owning session's `backend_data`, or 0 when free.
    session_key: portable_atomic::AtomicUsize,
    name: UnsafeCell<[u8; NODE_NAME_BUF_LEN]>,
    namespace_: UnsafeCell<[u8; NODE_NAME_BUF_LEN]>,
    backend_data: UnsafeCell<*mut c_void>,
}

impl NodeSlot {
    const fn empty() -> Self {
        Self {
            session_key: portable_atomic::AtomicUsize::new(0),
            name: UnsafeCell::new([0u8; NODE_NAME_BUF_LEN]),
            namespace_: UnsafeCell::new([0u8; NODE_NAME_BUF_LEN]),
            backend_data: UnsafeCell::new(core::ptr::null_mut()),
        }
    }
}

// SAFETY: a slot is claimed by a CAS on `session_key` from 0, and only the
// claiming thread writes its cells before any other reader can match it (a
// reader matches on `session_key` AND the names, which are written first).
// Entity creation is a setup-time operation on the executor thread.
unsafe impl Sync for NodeSlot {}

// GitHub #6518.
/// Slots in the node table: [`MAX_NODES`], or the census executor's node
/// count in a build that links the recorder (`recorder-slot`), whichever is
/// larger. A census binds more nodes than the contract declares when the
/// code creates more, and a full table refuses the node instead of recording
/// it (`nros_rmw::census`).
#[cfg(feature = "recorder-slot")]
pub const NODE_TABLE_SLOTS: usize = if nros_rmw::census::MAX_NODES > MAX_NODES {
    nros_rmw::census::MAX_NODES
} else {
    MAX_NODES
};
/// Slots in the node table: [`MAX_NODES`].
#[cfg(not(feature = "recorder-slot"))]
pub const NODE_TABLE_SLOTS: usize = MAX_NODES;

static NODE_TABLE: [NodeSlot; NODE_TABLE_SLOTS] = {
    #[allow(clippy::declare_interior_mutable_const)]
    const E: NodeSlot = NodeSlot::empty();
    [E; NODE_TABLE_SLOTS]
};

/// Release every node this session claimed. Called from `destroy_session`: a
/// static table that is never reclaimed would let a long-running image that
/// opens and closes sessions exhaust it.
/// Hand this session's node slots back, telling the backend first.
///
/// Issue 0800 — `create_node` was dispatched and `destroy_node` never was, so a
/// backend that allocated state in the create leaked it on every session close:
/// the shim forgot the node and the backend was never told it was gone. Nothing
/// caught it because `destroy_node` had no producer AND no consumer, which is
/// the state that reads as "optional slot" and is indistinguishable from
/// "nobody wired the other half".
///
/// Order matters: the nodes go before `destroy_session`, because a backend's
/// node state hangs off its session state.
fn release_session_nodes(
    session_key: usize,
    vtable: &'static NrosRmwVtable,
    session_view: &mut NrosRmwSession,
) {
    if session_key == 0 {
        return;
    }
    for slot in NODE_TABLE.iter() {
        if slot.session_key.load(Ordering::Acquire) != session_key {
            continue;
        }
        // SAFETY: written once by the claiming thread before the slot became
        // findable, and this session owns it.
        let backend_data = unsafe { *slot.backend_data.get() };
        if let Some(destroy) = vtable.destroy_node
            && !backend_data.is_null()
        {
            let mut view = node_view_of(slot, session_view);
            // SAFETY: `view` describes a node this session created through
            // `create_node`, and the session is still open.
            let ret = unsafe { destroy(&mut view) };
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "destroy_node failed with {}; the backend may still hold node state",
                    ret
                );
            }
        }
        // SAFETY: same slot ownership as above; cleared before the slot is
        // published as free so a re-claim cannot see a stale pointer.
        unsafe { *slot.backend_data.get() = core::ptr::null_mut() };
        slot.session_key.store(0, Ordering::Release);
    }
}

fn slot_str(cell: &UnsafeCell<[u8; NODE_NAME_BUF_LEN]>) -> &str {
    // SAFETY: cells are written once by the thread that claimed the slot,
    // before `session_key` makes it findable.
    cstr_buf_to_str(unsafe { &*cell.get() })
}

fn find_node_slot(key: usize, name: &str, namespace: &str) -> Option<&'static NodeSlot> {
    NODE_TABLE.iter().find(|slot| {
        slot.session_key.load(Ordering::Acquire) == key
            && slot_str(&slot.name) == name
            && slot_str(&slot.namespace_) == namespace
    })
}

/// Issue 2947 -- say which node did not fit and which knob sizes the table.
/// Cold: it formats, on a path that has already failed.
#[cold]
#[inline(never)]
fn report_node_table_full(name: &str, namespace: &str) {
    nros_log::log_error!(
        nros_log::get_logger("nros_rmw_cffi"),
        "node table full ({} slot(s)): node '{}' in namespace '{}' does not fit; \
         raise NROS_RMW_MAX_NODES",
        NODE_TABLE_SLOTS,
        name,
        namespace
    );
}

fn claim_node_slot(key: usize, name: &str, namespace: &str) -> Option<&'static NodeSlot> {
    for slot in NODE_TABLE.iter() {
        if slot
            .session_key
            .compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            // SAFETY: the CAS above makes this thread the slot's owner, and a
            // reader cannot match it until the names are in place.
            unsafe {
                let _ = to_c_str(name, &mut *slot.name.get());
                let _ = to_c_str(namespace, &mut *slot.namespace_.get());
                *slot.backend_data.get() = core::ptr::null_mut();
            }
            return Some(slot);
        }
    }
    None
}

fn node_view_of(slot: &'static NodeSlot, session_view: &mut NrosRmwSession) -> NrosRmwNode {
    NrosRmwNode {
        name: slot.name.get().cast(),
        namespace_: slot.namespace_.get().cast(),
        session: session_view as *mut NrosRmwSession,
        _reserved: [0u8; 8],
        // SAFETY: written once by the claiming thread before use.
        backend_data: unsafe { *slot.backend_data.get() },
    }
}

// ============================================================================
// CffiSession
// ============================================================================
//
// Storage discipline:
// * Each Cffi* struct owns null-terminated name buffers as inline
//   arrays. The C-side typed entity struct is rebuilt fresh on every
//   FFI call via `make_*_view`, so move-invalidation of pointers
//   into the buffer is impossible — the pointer always points to the
//   *current* address of the buffer, computed at call time.
// * The backend writes `backend_data` (and `can_loan_messages` for
//   pub/sub entities)
//   into the FFI view; we copy the writes back into the Cffi*
//   struct's fields after the call.
// * Strings ARE immutable for the entity's lifetime, so backends that
//   stash the topic_name pointer for diagnostics see stable storage
//   *as long as the Cffi* struct is not moved.* The Phase 102.4
//   contract is "do not move a Cffi* struct after construction" —
//   nano-ros embeds them inside the executor arena, which doesn't
//   relocate.

const NAME_BUF_LEN: usize = 256;
/// Node name / namespace storage. 64, not `NAME_BUF_LEN`: the executor bounds
/// both at `heapless::String<64>`, so a name that reached us through it cannot
/// be longer, and four nodes of two 256-byte buffers would put 2 KiB of mostly
/// zeroes in every session on an MCU.
const NODE_NAME_BUF_LEN: usize = 64;
/// Per-string bound for a marshalled session property. 256 so a TLS
/// certificate PATH fits; a longer KEY is refused rather than truncated. On an
/// `alloc` build the strings go to one heap block sized by the data (issue
/// 2401), so a VALUE has no bound there (a whole document, phase-514 W3b);
/// without `alloc` this is the size of each stack buffer, and a longer value
/// is refused.
const SESSION_PROPERTY_BUF_LEN: usize = 256;
/// `usize` spelling of the header's `RMW_SESSION_MAX_PROPERTIES` (RFC-0054:
/// the header is the SSoT; bindgen emits it as `i32`).
const MAX_SESSION_PROPERTIES: usize = generated::RMW_SESSION_MAX_PROPERTIES as usize;

const HASH_BUF_LEN: usize = 128;

/// The refusals every property-carrying open makes, before anything is copied
/// (issue 2401 moved them out of the copy loop so both marshalling arms share
/// one spelling). Refused, never truncated, all `InvalidArgument`: more than
/// `RMW_SESSION_MAX_PROPERTIES` entries, an empty key or value, a key of
/// `SESSION_PROPERTY_BUF_LEN` bytes or more, and, on a build without `alloc`,
/// a value that long. `to_c_str` truncates, which for a name is a
/// wrong-but-visible entity and for a TLS certificate path is a session that
/// fails somewhere unrelated.
fn check_session_properties(properties: &[(&str, &str)]) -> Result<(), TransportError> {
    if properties.len() > MAX_SESSION_PROPERTIES {
        return Err(TransportError::InvalidArgument);
    }
    for (key, value) in properties {
        if key.is_empty() || value.is_empty() || key.len() >= SESSION_PROPERTY_BUF_LEN {
            return Err(TransportError::InvalidArgument);
        }
        // A value too long for a stack buffer is a whole configuration
        // document the backend parses itself (RFC-0109 D6, phase-514 W3b); it
        // fits only where the strings go to the heap.
        if cfg!(not(feature = "alloc")) && value.len() >= SESSION_PROPERTY_BUF_LEN {
            return Err(TransportError::InvalidArgument);
        }
    }
    Ok(())
}

/// Copy `properties` (already checked) into ONE heap block, each string
/// followed by its NUL, and point `entries` at them. The block is sized by the
/// data: two short properties cost a few dozen bytes, not 8 KiB. Exhaustion is
/// `BadAlloc` (issue 1551: a fallible reservation, never the aborting one).
/// The caller keeps the returned block alive across `create_session`.
#[cfg(feature = "alloc")]
fn marshal_on_heap(
    properties: &[(&str, &str)],
    entries: &mut [rmw_session_property_t; MAX_SESSION_PROPERTIES],
) -> Result<alloc::vec::Vec<u8>, TransportError> {
    let total: usize = properties.iter().map(|(k, v)| k.len() + v.len() + 2).sum();
    let mut block = alloc::vec::Vec::new();
    block
        .try_reserve_exact(total)
        .map_err(|_| TransportError::BadAlloc)?;
    for (key, value) in properties {
        block.extend_from_slice(key.as_bytes());
        block.push(0);
        block.extend_from_slice(value.as_bytes());
        block.push(0);
    }
    // Pointers are taken only after the last push, from the finished block,
    // by walking the same lengths again (no offset table on the stack). It
    // was reserved exactly, so it never moved anyway.
    let mut at = 0usize;
    for ((key, value), entry) in properties.iter().zip(entries.iter_mut()) {
        let key_ptr = block[at..].as_ptr();
        at += key.len() + 1;
        let value_ptr = block[at..].as_ptr();
        at += value.len() + 1;
        *entry = rmw_session_property_t {
            key: key_ptr.cast(),
            value: value_ptr.cast(),
        };
    }
    Ok(block)
}

/// Copy `properties` (already checked, so every string fits with its NUL)
/// into the caller's stack buffers and point `entries` at them. The no-`alloc`
/// arm: there is no heap to size by the data, so the buffers are the bound.
#[cfg(not(feature = "alloc"))]
fn marshal_on_stack(
    properties: &[(&str, &str)],
    bufs: &mut [[[u8; SESSION_PROPERTY_BUF_LEN]; 2]; MAX_SESSION_PROPERTIES],
    entries: &mut [rmw_session_property_t; MAX_SESSION_PROPERTIES],
) {
    for (((key, value), [kb, vb]), entry) in properties
        .iter()
        .zip(bufs.iter_mut())
        .zip(entries.iter_mut())
    {
        kb[..key.len()].copy_from_slice(key.as_bytes());
        kb[key.len()] = 0;
        vb[..value.len()].copy_from_slice(value.as_bytes());
        vb[value.len()] = 0;
        *entry = rmw_session_property_t {
            key: kb.as_ptr().cast(),
            value: vb.as_ptr().cast(),
        };
    }
}

/// Session backed by a C vtable.
pub struct CffiSession {
    vtable: &'static NrosRmwVtable,
    /// Borrowed-pointer storage for `node_name`. Outlives the session.
    node_name_buf: [u8; NAME_BUF_LEN],
    /// Borrowed-pointer storage for `namespace_`, filled at open from
    /// `RmwConfig::namespace` — issue 1444.
    ///
    /// It read "empty for now … reserved for future use" for as long as the
    /// field existed, and that comment WAS the bug: `rmw_vtable.h` promises a
    /// backend an `rmw_session_t` "with `node_name` / `namespace_` already
    /// filled", `Executor::open` had been filling `RmwConfig { namespace, .. }`
    /// all along, and only this seam dropped it — so every namespaced image
    /// advertised its SESSION node at the root while its per-node entities went
    /// where they belonged, and `ros2 node list` printed both without either
    /// looking wrong.
    ///
    /// EMPTY is passed through, not defaulted: the backend already reads an
    /// empty namespace as the root (`shim/session.rs`, "Treat empty namespace
    /// as root"), and a second default here would be a second place for the two
    /// to disagree.
    namespace_buf: [u8; NAME_BUF_LEN],
    /// Backend-private state, written by `vtable.create_session`.
    backend_data: *mut c_void,
    /// The domain this session was opened on. Kept because the entity paths
    /// need it and could not otherwise recover it: `create_session` consumed
    /// it and nothing stored it, so a caller with no support context silently
    /// fell back to domain 0 while the session itself was on another domain
    /// (issue 0801).
    domain_id: u32,
    /// What the REGISTERED backend said it honours, read once at open through
    /// `vtable.supported_qos_policies` (issue 1329).
    ///
    /// Cached rather than asked per create for two reasons, and the second is
    /// the load-bearing one: `Session::supported_qos_policies` takes `&self`
    /// while reaching the slot needs a `&mut` session view, and an answer that
    /// changed between two `create_publisher` calls would make one entity's
    /// refusal and another's acceptance depend on when they ran. The slot's
    /// contract is per session, so once per session is when to ask.
    qos_policies: nros_rmw::QoSPolicyMask,
}

/// phase-381 W5/W6 — the C graph visitor, turned back into a Rust closure call.
///
/// `ctx` is a `*mut &mut dyn FnMut(...)`, which is how the borrowed closure
/// crosses the C boundary. The strings are BORROWED for this call only, which
/// is the contract on both sides.
///
/// A name that is not valid UTF-8 is SKIPPED rather than lossily converted: a
/// mangled node name is a different, plausible node.
///
/// # Safety
/// Called only by a backend slot this crate handed `ctx` to.
unsafe extern "C" fn node_visit_trampoline(
    ctx: *mut core::ffi::c_void,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    enclave: *const core::ffi::c_char,
) -> bool {
    if ctx.is_null() || node_name.is_null() || node_namespace.is_null() {
        return true; // skip this entry, keep enumerating
    }
    let cb = unsafe { &mut *(ctx as *mut &mut dyn FnMut(&str, &str, Option<&str>) -> bool) };
    let (Ok(name), Ok(ns)) = (
        unsafe { core::ffi::CStr::from_ptr(node_name) }.to_str(),
        unsafe { core::ffi::CStr::from_ptr(node_namespace) }.to_str(),
    ) else {
        return true;
    };
    let enc = if enclave.is_null() {
        None
    } else {
        unsafe { core::ffi::CStr::from_ptr(enclave) }.to_str().ok()
    };
    cb(name, ns, enc)
}

/// Longest node name / namespace / topic this seam passes to a backend slot.
///
/// A longer one is REFUSED (`BufferTooSmall`), not truncated: a truncated node
/// name is a different, plausible node, and this seam's whole job is answering
/// "which node".
const GRAPH_NAME_CAP: usize = 256;

/// phase-381 — the C endpoint-info visitor, back into a Rust closure call.
///
/// Mirrors [`names_and_types_visit_trampoline`]. `qos_profile` is deliberately
/// dropped: `GraphEndpointInfo` carries no `qos` field, because no backend can
/// fill it with a GRANTED profile today and reporting the requested one would
/// be the plausible wrong answer the slot exists to avoid.
///
/// # Safety
/// Called only by a backend slot this crate handed `ctx` to.
unsafe extern "C" fn endpoint_info_visit_trampoline(
    ctx: *mut core::ffi::c_void,
    info: *const generated::rmw_topic_endpoint_info_t,
) -> bool {
    if ctx.is_null() || info.is_null() {
        return true; // skip this entry, keep enumerating
    }
    let info = unsafe { &*info };
    let cb = unsafe { &mut *(ctx as *mut &mut dyn FnMut(&GraphEndpointInfo<'_>) -> bool) };

    // Each borrowed string is skipped rather than lossily converted, for the
    // same reason as the names-and-types side.
    let cstr = |p: *const core::ffi::c_char| -> Option<&str> {
        if p.is_null() {
            None
        } else {
            unsafe { core::ffi::CStr::from_ptr(p) }.to_str().ok()
        }
    };
    let (Some(node_name), Some(node_namespace), Some(topic_type)) = (
        cstr(info.node_name),
        cstr(info.node_namespace),
        cstr(info.topic_type),
    ) else {
        return true;
    };

    let view = GraphEndpointInfo {
        node_name,
        node_namespace,
        topic_type,
        is_publisher: info.endpoint_type == generated::rmw_endpoint_type_t::RMW_ENDPOINT_PUBLISHER,
        endpoint_gid: info.endpoint_gid.data,
        // issue 1973 — what the backend matched this endpoint on; the
        // best-available resolution folds it.
        qos: qos_from_c(&info.qos_profile),
    };
    cb(&view)
}

/// phase-381 — the C names-and-types visitor, back into a Rust closure call.
///
/// # Safety
/// Called only by a backend slot this crate handed `ctx` to.
unsafe extern "C" fn names_and_types_visit_trampoline(
    ctx: *mut core::ffi::c_void,
    name: *const core::ffi::c_char,
    types: *const *const core::ffi::c_char,
    types_count: usize,
) -> bool {
    if ctx.is_null() || name.is_null() {
        return true; // skip this entry, keep enumerating
    }
    let cb = unsafe { &mut *(ctx as *mut &mut dyn FnMut(&str, &[&str]) -> bool) };
    let Ok(name) = (unsafe { core::ffi::CStr::from_ptr(name) }).to_str() else {
        return true;
    };
    // Bounded on the stack: the C side owns the array for this call only, and a
    // type that is not valid UTF-8 is SKIPPED rather than lossily converted — a
    // mangled type name is a different, plausible type.
    const TYPES_MAX: usize = 8;
    let mut buf: [&str; TYPES_MAX] = [""; TYPES_MAX];
    let mut n = 0usize;
    if !types.is_null() {
        for i in 0..types_count.min(TYPES_MAX) {
            let p = unsafe { *types.add(i) };
            if p.is_null() {
                continue;
            }
            if let Ok(t) = (unsafe { core::ffi::CStr::from_ptr(p) }).to_str() {
                buf[n] = t;
                n += 1;
            }
        }
    }
    cb(name, &buf[..n])
}

/// Shared body for `count_publishers` / `count_subscribers`, and (issue
/// 1978) `count_clients` / `count_services`, whose name is a service name.
fn count_on_topic(
    view: &NrosRmwSession,
    f: unsafe extern "C" fn(
        *const NrosRmwSession,
        *const core::ffi::c_char,
        *mut usize,
    ) -> NrosRmwRet,
    topic_name: &str,
) -> Result<usize, TransportError> {
    // NUL-terminate on the stack; the C side borrows for the call only.
    const NAME_MAX: usize = 256;
    if topic_name.len() >= NAME_MAX {
        return Err(TransportError::InvalidArgument);
    }
    let mut buf = [0u8; NAME_MAX];
    buf[..topic_name.len()].copy_from_slice(topic_name.as_bytes());
    let mut out: usize = 0;
    let rc = unsafe {
        f(
            view as *const NrosRmwSession,
            buf.as_ptr() as *const core::ffi::c_char,
            &mut out,
        )
    };
    if rc == NROS_RMW_RET_OK {
        Ok(out)
    } else {
        Err(error_from_ret(rc))
    }
}

impl CffiSession {
    /// Domain this session was opened on. Authoritative: it is the value the
    /// backend actually got, not a re-derivation that can disagree with it.
    pub fn domain_id(&self) -> u32 {
        self.domain_id
    }

    /// The serialization format THIS session's
    /// backend speaks, as a NUL-terminated C string with `'static` lifetime,
    /// or NULL when the backend does not declare one.
    ///
    /// **Not** `<Self as Session>::SERIALIZATION_FORMAT`. That const is the
    /// trait default, `"cdr"`, and it is a lie for this type specifically:
    /// `CffiSession` is the one session that does not know its own backend at
    /// compile time — the vtable arrives at run time through
    /// `nros_rmw_cffi_register_named`, and an image may register several. The
    /// per-session answer therefore has to come from the vtable, which is the
    /// whole reason the slot got a body.
    ///
    /// A NULL slot answers NULL rather than `"cdr"`: a backend that declines
    /// to say what it speaks has not said `"cdr"`, and guessing on its behalf
    /// is the mistake `get_implementation_identifier`'s doc once made, since
    /// corrected. Every in-tree backend fills the slot, so NULL means a foreign
    /// vtable or one older than the slot.
    pub fn serialization_format_cstr(&self) -> *const core::ffi::c_char {
        match self.vtable.get_serialization_format {
            // SAFETY: the slot is a non-NULL fn pointer a registered backend
            // installed; it takes no arguments and returns static storage.
            Some(f) => unsafe { f() },
            None => core::ptr::null(),
        }
    }

    /// [`serialization_format_cstr`](Self::serialization_format_cstr) as a
    /// Rust string. `None` for a NULL slot or a non-UTF-8 answer.
    pub fn serialization_format(&self) -> Option<&'static str> {
        let ptr = self.serialization_format_cstr();
        if ptr.is_null() {
            return None;
        }
        // SAFETY: a backend's format name is a `'static` NUL-terminated string
        // literal — the slot's contract, and what every in-tree body returns.
        unsafe { core::ffi::CStr::from_ptr(ptr) }.to_str().ok()
    }

    /// The backend's name — `rmw_get_implementation_identifier()`, per session
    /// — as a NUL-terminated C string with `'static` lifetime, or NULL.
    ///
    /// The vtable's `get_implementation_identifier` slot when the backend
    /// fills it; otherwise the name this session's vtable was REGISTERED under
    /// (`nros_rmw_cffi_register_named`), which is the slot's documented
    /// NULL-slot fallback. That fallback is a fact the registry holds, not a
    /// guess on the backend's behalf — unlike a format, a backend's name is
    /// exactly what registering it stated. NULL only for a vtable that never
    /// went through the registry (a test opening one directly).
    pub fn implementation_identifier_cstr(&self) -> *const core::ffi::c_char {
        identifier_cstr_of(self.vtable)
    }

    /// [`implementation_identifier_cstr`](Self::implementation_identifier_cstr)
    /// as a Rust string. `None` for no answer or a non-UTF-8 one.
    pub fn implementation_identifier(&self) -> Option<&'static str> {
        identifier_str(self.implementation_identifier_cstr())
    }

    /// `make_view` from a shared borrow; the backend reads the view and never
    /// writes through it.
    fn view_shared(&self) -> NrosRmwSession {
        NrosRmwSession {
            node_name: self.node_name_buf.as_ptr().cast(),
            namespace_: self.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        }
    }

    fn make_view(&mut self) -> NrosRmwSession {
        NrosRmwSession {
            node_name: self.node_name_buf.as_ptr().cast(),
            namespace_: self.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        }
    }

    /// Phase 376 W5/B1 — find or create the node an entity belongs to, and
    /// return a view a `create_*` slot can take.
    ///
    /// This replaces `entity_view`, which fabricated a per-call
    /// `NrosRmwSession` whose `node_name` carried the entity's owning node.
    /// That worked and cost no ABI change, which is why phase-268 chose it —
    /// but it meant a backend learned about a node by reading a STRING off a
    /// session it was also using for transport state, and had to re-derive the
    /// set of nodes itself. zenoh does precisely that, linear-scanning declared
    /// liveliness tokens to answer "have I seen this node before".
    ///
    /// Now the runtime owns that question: `create_node` fires once per
    /// distinct `(name, namespace)`, which is only true because
    /// `Executor::create_node` deduplicates too (W5/B1.a).
    ///
    /// The returned `rmw_node_t` borrows `session_view` and the table's name
    /// cells, so the caller keeps `session_view` alive across the slot call —
    /// the same discipline `entity_view` documented, moved one level up.
    fn node_slot(
        &mut self,
        node_name: Option<&str>,
        namespace: &str,
        session_view: &mut NrosRmwSession,
    ) -> Result<NrosRmwNode, TransportError> {
        let key = self.backend_data as usize;
        if key == 0 {
            return Err(TransportError::InvalidArgument);
        }

        // No node identity on the entity (direct-RMW / single-node path): fall
        // back to the session's own open-time name, which is what phase-268's
        // fallback did and keeps a one-node image working unchanged.
        let mut scratch = [0u8; NODE_NAME_BUF_LEN];
        let name: &str = match node_name {
            Some(n) if !n.is_empty() => n,
            _ => {
                let owned = self.node_name();
                let len = owned.len().min(NODE_NAME_BUF_LEN - 1);
                scratch[..len].copy_from_slice(&owned.as_bytes()[..len]);
                cstr_buf_to_str(&scratch)
            }
        };

        // Issue 2947 -- the ROOT namespace has one spelling here, `/`. Entities
        // reach this seam with `""` (no namespace stated: the session's own
        // open-time identity, a direct-RMW entity) and with `/` (a node the
        // executor announces), and they are the same node. Kept apart, they
        // were two triples: a one-node image's table (NROS_RMW_MAX_NODES = 1,
        // derived) refused the second, so the node's `/rosout` writer was never
        // created, and a larger table would have declared the node twice.
        let namespace = nros_rmw::canonical_namespace(namespace);

        // Truncating would MERGE two distinct nodes into one record and then
        // declare the wrong identity on the graph, so it is refused. The
        // executor bounds both at 64, so a name that arrived through it fits.
        if name.len() >= NODE_NAME_BUF_LEN || namespace.len() >= NODE_NAME_BUF_LEN {
            return Err(TransportError::InvalidArgument);
        }

        if let Some(slot) = find_node_slot(key, name, namespace) {
            return Ok(node_view_of(slot, session_view));
        }

        // A full table is a COMPILE-TIME capacity, so it is a configuration
        // fact (issue 0465's rule for zpico's pools), never a connection
        // failure: it said `ConnectionFailed` until issue 2947, which is how a
        // refused `/rosout` writer read as a network fault.
        let Some(slot) = claim_node_slot(key, name, namespace) else {
            report_node_table_full(name, namespace);
            return Err(TransportError::InvalidConfig);
        };

        // A backend with no `create_node` keeps working: the node is then a
        // pure identity carrier with a NULL `backend_data`, which is what every
        // backend that has not implemented the slot already sees.
        if let Some(create) = self.vtable.create_node {
            let mut view = node_view_of(slot, session_view);
            let ret = unsafe {
                create(
                    session_view as *mut NrosRmwSession,
                    view.name,
                    view.namespace_,
                    &mut view,
                )
            };
            if ret != NROS_RMW_RET_OK {
                slot.session_key.store(0, Ordering::Release);
                return Err(error_from_ret(ret));
            }
            // SAFETY: this thread claimed the slot above and nothing else
            // writes it.
            unsafe { *slot.backend_data.get() = view.backend_data };
        }
        Ok(node_view_of(slot, session_view))
    }

    /// Node name passed at session-open time.
    pub fn node_name(&self) -> &str {
        cstr_buf_to_str(&self.node_name_buf)
    }

    /// Node namespace passed at session-open time.
    ///
    /// The sibling of [`node_name`](Self::node_name), and its absence was part
    /// of why the buffer stayed empty unnoticed: `node_name_buf` had a reader
    /// and `namespace_buf` had only the borrowed pointer a backend follows, so
    /// nothing in Rust could ask what the session's namespace was.
    ///
    /// `""` means the image declares none, which every backend reads as the
    /// root. It is NOT normalised here — see `namespace_buf`.
    pub fn namespace(&self) -> &str {
        cstr_buf_to_str(&self.namespace_buf)
    }

    /// Open a new session via the **default** registered vtable
    /// (first entry in the registry — the RMW_IMPLEMENTATION-style
    /// fast path for single-backend builds).
    ///
    /// For explicit backend selection in multi-backend (bridge)
    /// binaries, use [`open_named`](Self::open_named).
    pub fn open(
        locator: &str,
        mode: u8,
        domain_id: u32,
        node_name: &str,
        namespace: &str,
    ) -> Result<Self, TransportError> {
        let vtable = get_vtable()?;
        Self::open_with_vtable(
            vtable,
            locator,
            mode,
            domain_id,
            node_name,
            namespace,
            core::ptr::null(),
        )
    }

    /// Open a session carrying backend-specific configuration
    /// properties (`RmwConfig::properties` across the C seam).
    ///
    /// This is the rung that was missing. `RmwConfig` has carried
    /// `properties` since it existed and every Rust backend reads them, but
    /// nothing between the runtime and the vtable passed them on: this
    /// function's non-properties sibling handed `create_session` a NULL
    /// options pointer, and the Rust-backend adapter on the far side built
    /// `properties: &[]` unconditionally. So the only way to set a zenoh
    /// `listen` endpoint, a TLS certificate or a scouting timeout was to build
    /// an `RmwConfig` by hand in hosted Rust — a C or C++ image could state
    /// none of it, on any platform.
    ///
    /// Refused, never truncated: more than `RMW_SESSION_MAX_PROPERTIES`
    /// entries, an empty key or value, a key longer than
    /// `SESSION_PROPERTY_BUF_LEN`, or (without `alloc`) a value that long.
    /// All are `TransportError::InvalidArgument`; an exhausted heap on an
    /// `alloc` build is `TransportError::BadAlloc`.
    pub fn open_with_properties(
        locator: &str,
        mode: u8,
        domain_id: u32,
        node_name: &str,
        namespace: &str,
        properties: &[(&str, &str)],
    ) -> Result<Self, TransportError> {
        let vtable = get_vtable()?;
        if properties.is_empty() {
            return Self::open_with_vtable(
                vtable,
                locator,
                mode,
                domain_id,
                node_name,
                namespace,
                core::ptr::null(),
            );
        }
        Self::open_marshalling_properties(
            vtable, locator, mode, domain_id, node_name, namespace, properties,
        )
    }

    /// The property-carrying half of [`open_with_properties`], kept in its own
    /// never-inlined frame so only a call that has properties to carry pays
    /// for marshalling them. An MCU image that configures nothing pays nothing.
    ///
    /// Issue 2401: `create_session` takes every property at once, as an array
    /// of NUL-terminated strings borrowed for the call (`rmw_entity.h`), so
    /// all `2 x n` C strings must exist together; the seam cannot hand them
    /// over one at a time. Where to put them is therefore the whole question:
    ///
    /// - **`alloc` build** ([`marshal_on_heap`]): one allocation, packed and
    ///   sized by the data actually stated, freed when the open returns. The
    ///   stack holds only the entry array. This used to be
    ///   `RMW_SESSION_MAX_PROPERTIES x 2 x SESSION_PROPERTY_BUF_LEN` = 8 KiB
    ///   of stack whatever the data, which made it the largest frame on every
    ///   RTOS's open path (8,472 B on Cortex-M7).
    /// - **no `alloc`** ([`marshal_on_stack`]): the fixed stack buffers, as
    ///   before. There is no heap to ask, and a shared static would need a
    ///   lock every concurrent open could contend on, plus 8 KiB of `.bss` in
    ///   every image whether it opens with properties or not.
    ///
    /// The refusals are the same on both: see [`check_session_properties`].
    #[inline(never)]
    fn open_marshalling_properties(
        vtable: &'static NrosRmwVtable,
        locator: &str,
        mode: u8,
        domain_id: u32,
        node_name: &str,
        namespace: &str,
        properties: &[(&str, &str)],
    ) -> Result<Self, TransportError> {
        check_session_properties(properties)?;
        let mut entries = [rmw_session_property_t {
            key: core::ptr::null(),
            value: core::ptr::null(),
        }; MAX_SESSION_PROPERTIES];
        #[cfg(feature = "alloc")]
        let _strings = marshal_on_heap(properties, &mut entries)?;
        #[cfg(not(feature = "alloc"))]
        let mut bufs = [[[0u8; SESSION_PROPERTY_BUF_LEN]; 2]; MAX_SESSION_PROPERTIES];
        #[cfg(not(feature = "alloc"))]
        marshal_on_stack(properties, &mut bufs, &mut entries);
        let options = NrosRmwSessionOptions {
            localhost_only: 0,
            _reserved: [0u8; 7],
            enclave: core::ptr::null(),
            properties: entries.as_ptr(),
            property_count: properties.len(),
        };
        // `_strings` / `bufs` outlive this call, which is all the ABI asks:
        // the strings are borrowed for the duration of `create_session`.
        Self::open_with_vtable(
            vtable, locator, mode, domain_id, node_name, namespace, &options,
        )
    }

    /// Open a new session against a named backend.
    /// Resolves `rmw_name` against the registry,
    /// returns `Err(TransportError::InvalidArgument)` if no backend
    /// is registered under that name.
    pub fn open_named(
        rmw_name: &str,
        locator: &str,
        mode: u8,
        domain_id: u32,
        node_name: &str,
        namespace: &str,
    ) -> Result<Self, TransportError> {
        // C-string-marshal `rmw_name` on the stack — registry lookup
        // expects NUL-terminated UTF-8.
        let mut name_buf = [0u8; BACKEND_NAME_MAX];
        if rmw_name.len() >= BACKEND_NAME_MAX {
            return Err(TransportError::InvalidArgument);
        }
        name_buf[..rmw_name.len()].copy_from_slice(rmw_name.as_bytes());
        // name_buf[rmw_name.len()] is already 0.
        let raw = unsafe { nros_rmw_cffi_lookup(name_buf.as_ptr() as *const _) };
        if raw.is_null() {
            return Err(TransportError::InvalidArgument);
        }
        // SAFETY: registry-issued pointer; valid for the program's lifetime.
        let vtable = unsafe { &*raw };
        Self::open_with_vtable(
            vtable,
            locator,
            mode,
            domain_id,
            node_name,
            namespace,
            core::ptr::null(),
        )
    }

    /// [`open_named`](Self::open_named) carrying backend-specific
    /// configuration properties — see [`open_with_properties`](Self::open_with_properties).
    pub fn open_named_with_properties(
        rmw_name: &str,
        locator: &str,
        mode: u8,
        domain_id: u32,
        node_name: &str,
        namespace: &str,
        properties: &[(&str, &str)],
    ) -> Result<Self, TransportError> {
        let mut name_buf = [0u8; BACKEND_NAME_MAX];
        if rmw_name.len() >= BACKEND_NAME_MAX {
            return Err(TransportError::InvalidArgument);
        }
        name_buf[..rmw_name.len()].copy_from_slice(rmw_name.as_bytes());
        let raw = unsafe { nros_rmw_cffi_lookup(name_buf.as_ptr() as *const _) };
        if raw.is_null() {
            return Err(TransportError::InvalidArgument);
        }
        // SAFETY: registry-issued pointer; valid for the program's lifetime.
        let vtable = unsafe { &*raw };
        if properties.is_empty() {
            return Self::open_with_vtable(
                vtable,
                locator,
                mode,
                domain_id,
                node_name,
                namespace,
                core::ptr::null(),
            );
        }
        Self::open_marshalling_properties(
            vtable, locator, mode, domain_id, node_name, namespace, properties,
        )
    }

    fn open_with_vtable(
        vtable: &'static NrosRmwVtable,
        locator: &str,
        mode: u8,
        domain_id: u32,
        node_name: &str,
        namespace: &str,
        options: *const NrosRmwSessionOptions,
    ) -> Result<Self, TransportError> {
        let mut loc_buf = [0u8; NAME_BUF_LEN];
        let loc_ptr = to_c_str(locator, &mut loc_buf);

        let mut session = Self {
            vtable,
            node_name_buf: [0u8; NAME_BUF_LEN],
            namespace_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::null_mut(),
            domain_id,
            qos_policies: nros_rmw::QoSPolicyMask::NONE,
        };
        let _ = to_c_str(node_name, &mut session.node_name_buf);
        // Issue 1444 — the other half of what `rmw_vtable.h` promises
        // `create_session`. Written BEFORE `view` borrows the buffer, and
        // passed through as given: an empty namespace is the root at the
        // backend, so normalising it here would be a second default.
        let _ = to_c_str(namespace, &mut session.namespace_buf);

        let mut view = NrosRmwSession {
            node_name: session.node_name_buf.as_ptr().cast(),
            namespace_: session.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: core::ptr::null_mut(),
        };
        let ret = unsafe {
            (vtable.create_session.expect("rmw vtable: create_session"))(
                loc_ptr,
                mode,
                domain_id,
                session.node_name_buf.as_ptr().cast(),
                // issue 0808 — NULL is "every default"; phase-206 W3 made this
                // a real argument. A caller reaches the backend's own
                // configuration through this struct rather than through a
                // locator it would have to parse
                // ([`open_with_properties`](Self::open_with_properties)).
                options,
                &mut view,
            )
        };
        // Phase 156.4 — diagnostic for bridge runtime
        // ConnectionFailed investigation. Logs the raw ret +
        // post-open backend_data state so callers see which of
        // the two failure paths fired. Gated on env var so
        // production traffic stays quiet.
        // issue 0589 — `nros_log`, never std stdio (fatal on Zephyr
        // native_sim). The env gate stays: it decides whether to FORMAT, which
        // is the cost worth avoiding on a hot open path; the level would only
        // decide whether to emit.
        // phase-359 W10 stage B — through the C library, so the trace works on
        // every hosted build and no longer needs this crate's `std`.
        #[cfg(target_os = "linux")]
        if trace_open_enabled() {
            nros_log::log_info!(
                nros_log::get_logger("nros_rmw_cffi"),
                "open: locator={locator:?} mode={mode} ret={ret} backend_data={:p}",
                view.backend_data
            );
        }
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        if view.backend_data.is_null() {
            return Err(TransportError::ConnectionFailed);
        }
        session.backend_data = view.backend_data;
        session.qos_policies = read_supported_qos_policies(vtable, &mut view);
        Ok(session)
    }
}

/// Ask the registered backend which QoS policies it honours (issue 1329).
///
/// A NULL slot, a non-OK return, or a mask carrying bits this build has no
/// name for all resolve to what the backend has actually established, which is
/// nothing above the bits it named. See the slot's header block for why the
/// absence is `NONE` and not the union it replaced.
fn read_supported_qos_policies(
    vtable: &'static NrosRmwVtable,
    view: &mut NrosRmwSession,
) -> nros_rmw::QoSPolicyMask {
    let Some(ask) = vtable.supported_qos_policies else {
        // Once per session, not per entity: the creates that follow each fail
        // with `IncompatibleQos` naming their own policy, and a line per
        // entity would bury the one line that says why.
        nros_log::log_warn!(
            nros_log::get_logger("nros_rmw_cffi"),
            "the registered backend fills no `supported_qos_policies` slot, so it has \
             declared no QoS policy it honours. Every entity stating a policy will be \
             refused with IncompatibleQos. Fill the slot in the backend's vtable."
        );
        return nros_rmw::QoSPolicyMask::NONE;
    };
    let mut mask: u32 = 0;
    // SAFETY: `view` describes the session just created, and the slot is one
    // the registered backend installed.
    let rc = unsafe { ask(view as *const NrosRmwSession, &mut mask) };
    if rc != NROS_RMW_RET_OK {
        nros_log::log_warn!(
            nros_log::get_logger("nros_rmw_cffi"),
            "the backend's `supported_qos_policies` returned {rc}; treating it as \
             'honours nothing'."
        );
        return nros_rmw::QoSPolicyMask::NONE;
    }
    // A bit outside the vocabulary this build knows is dropped rather than
    // trusted: it can only come from a backend built against a LATER header,
    // and admitting an unknown policy is the over-claim this slot exists to
    // end.
    nros_rmw::QoSPolicyMask(mask & QOS_POLICY_ALL)
}

/// The C `NROS_RMW_QOS_POLICY_*` macros and `nros_rmw::QoSPolicyMask` are one
/// vocabulary written twice — the hand-mirror class (issue 0160), and this one
/// decides whether an application's entity is created at all. A backend
/// setting bit 7 and the runtime reading bit 7 as a different policy is a
/// wrong ACCEPTANCE, which is silent, so the agreement is asserted at compile
/// time here rather than trusted.
///
/// `check-qos-mask-derivation` checks the same pair without a build, for the
/// fast lane; this is the one that cannot be skipped by a target that does not
/// run gates.
const _: () = {
    use nros_rmw::QoSPolicyMask as M;
    assert!(NROS_RMW_QOS_POLICY_RELIABILITY as u32 == M::RELIABILITY.0);
    assert!(NROS_RMW_QOS_POLICY_DURABILITY_VOLATILE as u32 == M::DURABILITY_VOLATILE.0);
    assert!(
        NROS_RMW_QOS_POLICY_DURABILITY_TRANSIENT_LOCAL as u32 == M::DURABILITY_TRANSIENT_LOCAL.0
    );
    assert!(NROS_RMW_QOS_POLICY_HISTORY as u32 == M::HISTORY.0);
    assert!(NROS_RMW_QOS_POLICY_DEPTH as u32 == M::DEPTH.0);
    assert!(NROS_RMW_QOS_POLICY_DEADLINE as u32 == M::DEADLINE.0);
    assert!(NROS_RMW_QOS_POLICY_LIFESPAN as u32 == M::LIFESPAN.0);
    assert!(NROS_RMW_QOS_POLICY_LIVELINESS_AUTOMATIC as u32 == M::LIVELINESS_AUTOMATIC.0);
    assert!(
        NROS_RMW_QOS_POLICY_LIVELINESS_MANUAL_BY_TOPIC as u32 == M::LIVELINESS_MANUAL_BY_TOPIC.0
    );
    assert!(NROS_RMW_QOS_POLICY_LIVELINESS_MANUAL_BY_NODE as u32 == M::LIVELINESS_MANUAL_BY_NODE.0);
    assert!(NROS_RMW_QOS_POLICY_LIVELINESS_LEASE as u32 == M::LIVELINESS_LEASE.0);
    assert!(
        NROS_RMW_QOS_POLICY_AVOID_ROS_NAMESPACE_CONVENTIONS as u32
            == M::AVOID_ROS_NAMESPACE_CONVENTIONS.0
    );
    assert!(NROS_RMW_QOS_POLICY_NONE as u32 == M::NONE.0);
    assert!(NROS_RMW_QOS_POLICY_CORE as u32 == M::CORE.0);
};

/// Every policy bit the C ABI names, as one mask.
///
/// Derived from the generated constants rather than written as a literal, so a
/// policy added to `rmw_entity.h` joins it with no edit here.
const QOS_POLICY_ALL: u32 = (NROS_RMW_QOS_POLICY_RELIABILITY
    | NROS_RMW_QOS_POLICY_DURABILITY_VOLATILE
    | NROS_RMW_QOS_POLICY_DURABILITY_TRANSIENT_LOCAL
    | NROS_RMW_QOS_POLICY_HISTORY
    | NROS_RMW_QOS_POLICY_DEPTH
    | NROS_RMW_QOS_POLICY_DEADLINE
    | NROS_RMW_QOS_POLICY_LIFESPAN
    | NROS_RMW_QOS_POLICY_LIVELINESS_AUTOMATIC
    | NROS_RMW_QOS_POLICY_LIVELINESS_MANUAL_BY_TOPIC
    | NROS_RMW_QOS_POLICY_LIVELINESS_MANUAL_BY_NODE
    | NROS_RMW_QOS_POLICY_LIVELINESS_LEASE
    | NROS_RMW_QOS_POLICY_AVOID_ROS_NAMESPACE_CONVENTIONS) as u32;

/// Report a QoS DOWNGRADE — the granted profile differing from the requested
/// one — once per entity, at creation.
///
/// Issue 0823 gave the runtime the ability to READ the granted QoS. This is the
/// half that makes it a diagnostic. Silence from a QoS mismatch is
/// indistinguishable from a topic-name typo, a domain split (issue 0801) and a
/// discovery failure (issue 0803); all three were run to ground this month and
/// each cost hours precisely because nothing separated them. A line naming the
/// field that changed separates this one in a sentence.
///
/// Only a DIFFERENCE is reported. Equality is the common case and printing it
/// would bury the signal — the same reason `nros_platform_task_init` only warns
/// when the kernel disagreed with the priority it was asked for.
///
/// Best-effort by construction: a backend with no read-back slot reports
/// nothing, which is correct rather than missing (zenoh-pico's QoS is
/// per-message flags with no negotiation to read).
#[cfg(feature = "alloc")]
fn report_qos_downgrade(kind: &str, name: &str, requested: &NrosRmwQos, granted: &NrosRmwQos) {
    // The generated constants are `i32` (bindgen) while the struct field is
    // `u8`; compare in the constants' type rather than casting them down.
    fn reliability(v: u8) -> &'static str {
        match v as i32 {
            NROS_RMW_RELIABILITY_RELIABLE => "RELIABLE",
            NROS_RMW_RELIABILITY_BEST_EFFORT => "BEST_EFFORT",
            _ => "?",
        }
    }
    fn durability(v: u8) -> &'static str {
        match v as i32 {
            NROS_RMW_DURABILITY_TRANSIENT_LOCAL => "TRANSIENT_LOCAL",
            NROS_RMW_DURABILITY_VOLATILE => "VOLATILE",
            _ => "?",
        }
    }
    // An `UNKNOWN` field is the backend saying it could not determine the
    // policy. Comparing it against the request would report every unreportable
    // policy as a downgrade, which is the inverse of the old bug and just as
    // wrong: silence is not a grant, and neither is it a change.
    if requested.reliability != granted.reliability
        && !is_unknown(granted.reliability, NROS_RMW_RELIABILITY_UNKNOWN)
    {
        nros_log::log_warn!(
            nros_log::get_logger("nros_rmw_cffi"),
            "{kind} `{name}`: asked for reliability {} and the backend granted {}. A RELIABLE \
             reader does not match a BEST_EFFORT writer, so this is the usual reason a pair \
             goes silent.",
            reliability(requested.reliability),
            reliability(granted.reliability)
        );
    }
    if requested.durability != granted.durability
        && !is_unknown(granted.durability, NROS_RMW_DURABILITY_UNKNOWN)
    {
        nros_log::log_warn!(
            nros_log::get_logger("nros_rmw_cffi"),
            "{kind} `{name}`: asked for durability {} and the backend granted {}.",
            durability(requested.durability),
            durability(granted.durability)
        );
    }
    if requested.depth != granted.depth && granted.depth != 0 {
        // Issue 2815 -- ONE warning per distinct (requested, granted) depth
        // pair, the rest at debug. A depth clamp is the backend's fixed
        // ceiling, so every endpoint asking the same depth gets the same
        // answer: an image serving the parameter services asks 1000 for each
        // of their twelve endpoints and zenoh-pico grants 4, which was twelve
        // identical warnings in the first 80 ms of boot -- the burst a
        // Nucleo-F767ZI faulted inside. Reliability and durability above stay
        // per entity: they are what silences a pair, and they are rare.
        if first_depth_downgrade(requested.depth, granted.depth) {
            nros_log::log_warn!(
                nros_log::get_logger("nros_rmw_cffi"),
                "{kind} `{name}`: asked for history depth {} and the backend granted {}. \
                 Further endpoints granted the same are logged at debug.",
                requested.depth,
                granted.depth
            );
        } else {
            nros_log::log_debug!(
                nros_log::get_logger("nros_rmw_cffi"),
                "{kind} `{name}`: asked for history depth {} and the backend granted {}.",
                requested.depth,
                granted.depth
            );
        }
    }
}

/// Issue 2815 -- whether this (requested, granted) depth pair is the first of
/// its kind since the last DIFFERENT pair, i.e. whether it earns a warning.
///
/// One word holds the last pair warned about. Load and store only, no
/// read-modify-write, because thumbv6m has no atomic compare-and-swap; two
/// threads racing on a new pair can each warn once, which is harmless. A
/// workload alternating between two pairs warns on every change, which is
/// what it should do: a new pair is new information.
#[cfg(feature = "alloc")]
fn first_depth_downgrade(requested: u16, granted: u16) -> bool {
    static LAST_WARNED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    first_depth_downgrade_in(&LAST_WARNED, requested, granted)
}

/// [`first_depth_downgrade`] over a caller's word, so a test owns its own.
#[cfg(feature = "alloc")]
fn first_depth_downgrade_in(
    last: &core::sync::atomic::AtomicU32,
    requested: u16,
    granted: u16,
) -> bool {
    let key = (u32::from(requested) << 16) | u32::from(granted);
    if last.load(Ordering::Relaxed) == key {
        return false;
    }
    last.store(key, Ordering::Relaxed);
    true
}

/// The C-ABI spelling of [`QoSProfile::QOS_PROFILE_UNKNOWN`] — every policy an
/// ABSENCE.
///
/// This is what a `*_get_actual_qos` out-struct is pre-loaded with, so a field
/// the backend does not overwrite reads as "I cannot report this" rather than
/// as a confident grant. Built from the Rust preset rather than restated, so
/// the two cannot drift.
fn qos_unknown_c() -> NrosRmwQos {
    // The conversion's only failure is `depth > u16::MAX`, and the preset's
    // depth is 0.
    NrosRmwQos::try_from(QoSProfile::QOS_PROFILE_UNKNOWN)
        .expect("QOS_PROFILE_UNKNOWN has depth 0 and therefore lowers")
}

/// Is this policy value the C ABI's `*_UNKNOWN` sentinel?
///
/// Only `report_qos_downgrade` asks, and that is `alloc`-only (it logs), so
/// this carries the same gate rather than sitting dead in a `no_std` build.
#[cfg(feature = "alloc")]
fn is_unknown(field: u8, unknown: i32) -> bool {
    field as i32 == unknown
}

/// Read the GRANTED QoS back off one entity.
///
/// The read-back is SIX slots — publisher, subscription, and the four
/// service/client directions — and every one of them is the same three steps:
/// pre-load the out-struct, call the slot, keep the answer.
/// `create_publisher` carried those three steps inline, and issue 1327 needed
/// four more copies of them — which is how the sizes-header mirror reached six
/// sites. One helper instead, generic over the entity type, since the slots
/// differ only in which handle they take.
///
/// **The pre-load is `UNKNOWN`, not the request.** It was the request until
/// this phase, and that inverted the slot's own contract: `rmw_vtable.h` says a
/// backend writes `*_UNKNOWN` for a policy it cannot determine, so a field
/// nobody overwrote read back as GRANTED — a caller comparing request against
/// answer saw agreement precisely where the backend had said nothing. Cyclone's
/// `qos_from_dds` overwrites exactly the fields whose `dds_qget_*` succeeds, so
/// the pre-load is the whole of the difference.
///
/// `None` means the backend has no read-back for this entity (NULL slot) or
/// declined this one (a non-OK return), which is a declared absence and not a
/// downgrade. Callers store [`qos_unknown_c`] for it — the same absence, spelled
/// per policy.
///
/// # Safety
/// `entity` must point at a live view of an entity this session created, and
/// `slot` must be a slot the registered vtable installed for that entity type.
unsafe fn read_granted_qos<E>(
    entity: *const E,
    slot: Option<unsafe extern "C" fn(*const E, *mut NrosRmwQos) -> NrosRmwRet>,
) -> Option<NrosRmwQos> {
    let read = slot?;
    let mut granted = qos_unknown_c();
    // SAFETY: the caller's contract, above.
    if unsafe { read(entity, &mut granted) } != NROS_RMW_RET_OK {
        return None;
    }
    Some(granted)
}

/// [`read_granted_qos`] plus the diagnostic line, and the granted profile for
/// the caller to RETAIN.
///
/// Returns what the entity will actually run: the backend's answer where it
/// has one, and [`qos_unknown_c`] where it does not — never the request, which
/// is the value this accessor exists to be different from.
///
/// # Safety
/// As [`read_granted_qos`].
unsafe fn granted_qos_of<E>(
    kind: &str,
    name: &str,
    requested: &NrosRmwQos,
    entity: *const E,
    slot: Option<unsafe extern "C" fn(*const E, *mut NrosRmwQos) -> NrosRmwRet>,
) -> NrosRmwQos {
    // SAFETY: the caller's contract.
    let Some(granted) = (unsafe { read_granted_qos(entity, slot) }) else {
        return qos_unknown_c();
    };
    #[cfg(feature = "alloc")]
    report_qos_downgrade(kind, name, requested, &granted);
    #[cfg(not(feature = "alloc"))]
    {
        let _ = (kind, name, requested);
    }
    granted
}

impl Session for CffiSession {
    /// The backend is chosen at run time here, so the trait's compile-time
    /// default would be a guess. Ask the vtable, and answer `None` when the
    /// slot is NULL: a backend that installed no body has not said what it
    /// speaks, which is the contract `rmw_vtable.h` states for the slot.
    ///
    /// A forwarder onto the inherent
    /// [`CffiSession::serialization_format`](CffiSession::serialization_format),
    /// which has always read the slot that way. Until phase-467 Q2 this impl
    /// `unwrap_or`-ed the trait constant instead, so the one session that
    /// cannot know its format at compile time was the one that guessed.
    fn serialization_format(&self) -> Option<&'static str> {
        CffiSession::serialization_format(self)
    }

    /// The vtable's answer, or the registered name — never the trait's `None`
    /// default, which is right only for a backend known at compile time.
    fn implementation_identifier(&self) -> Option<&'static str> {
        CffiSession::implementation_identifier(self)
    }

    /// phase-461 W2 / issue 1352 -- this session FORWARDS over a C vtable,
    /// and the vtable has no slot that carries a ring.
    ///
    /// `create_service` reaches the backend through
    /// `rmw_vtable.create_service` (`packages/core/nros-rmw-abi/include/nros/`),
    /// whose arguments are the node, the type support, the name, the domain
    /// and the QoS. A caller-owned inbox is four more words, so accepting one
    /// here means a second ABI slot and its bindgen regeneration -- not a
    /// default this session can answer `true` to on the backend's behalf. It
    /// stays `false` until that slot exists, which is the one thing standing
    /// between `nros-node`'s `PARAM_INBOX` and the zenoh ring that would hold
    /// it (the zenoh side has been caller-visible since W1).
    ///
    /// Deliberately NOT a runtime question of the vtable: the const is what
    /// lets the caller refuse at COMPILE time, and a session that answered
    /// from a vtable installed later could only refuse at boot.
    const SUPPORTS_CALLER_INBOX: bool = false;

    type Error = TransportError;
    type PublisherHandle = CffiPublisher;
    type SubscriptionHandle = CffiSubscription;
    type ServiceHandle = CffiService;
    type ClientHandle = CffiClient;

    fn create_publisher(
        &mut self,
        topic: &TopicInfo,
        qos: QoSProfile,
    ) -> Result<CffiPublisher, TransportError> {
        let mut hash_buf = [0u8; HASH_BUF_LEN];
        let hash_ptr = to_c_str(topic.type_hash, &mut hash_buf);
        // issue 1973 — resolve BEST_AVAILABLE here, the one seam every
        // backend's create passes through (`nros-node`'s session IS this
        // type), so no backend's create slot ever receives the request
        // value and its `*_get_actual_qos` reports the concrete choice. The
        // graph comes from the backend's own `get_*_info_by_topic` slot; a
        // NULL slot (XRCE, uORB) is "nothing discovered" — upstream's
        // documented default, see `QoSProfile::resolve_best_available`.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Publisher,
            topic.name,
            qos,
        );
        let qos_struct = NrosRmwQos::try_from(qos)?;
        // phase-301 (issue 0240) — the express hint travels in the options
        // struct, not the QoS profile. Either surface wins: the QoS profile
        // field (language APIs) or `TopicInfo::with_tx_express` (direct RMW).
        let options = rmw_publisher_options_t {
            tx_express: (topic.tx_express || qos.tx_express) as u8,
            // Issue 2956 -- asked for only where the backend has the slot that
            // publishes such a publisher; without it `publish_on_demand`
            // below falls back to `publish`, which needs a held writer.
            on_demand: (topic.on_demand && self.vtable.publish_on_demand.is_some()) as u8,
            // GitHub #7695 -- where the subscribers are; a backend may ignore it.
            locality: topic.locality.to_u8(),
            _reserved: 0,
            // GitHub #7382 -- a publisher that also sends companion frames must
            // reach the backend as one, as a companion subscription does.
            e2e_companion: e2e_companion_to_c(topic.companion_data_id),
        };

        let mut pub_state = CffiPublisher {
            vtable: self.vtable,
            topic_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            qos: qos_struct,
            // Overwritten with the backend's answer below, once the entity
            // exists. An absence until then, never the request.
            actual_qos: qos_unknown_c(),
            can_loan_messages: false,
            backend_data: core::ptr::null_mut(),
            polled_events: [const { Cell::new(None) }; PUB_EVENT_KINDS.len()],
            polling_events: Cell::new(false),
        };
        let topic_ptr = to_c_str(topic.name, &mut pub_state.topic_name_buf);
        let type_ptr = to_c_str(topic.type_name, &mut pub_state.type_name_buf);

        let mut view = NrosRmwPublisher {
            topic_name: topic_ptr,
            type_name: type_ptr,
            qos: qos_struct,
            can_loan_messages: false,
            _reserved: [0u8; 7],
            backend_data: core::ptr::null_mut(),
        };
        // Phase 376 W5/B1 — the entity is created ON ITS NODE. `session_view`
        // must outlive the call: `node_view` points the node's `session` field
        // at it.
        let mut session_view = self.make_view();
        let node_view = self.node_slot(topic.node_name, topic.namespace, &mut session_view)?;
        // The written spelling, for a recording backend behind the vtable; see
        // `written_name`. Staged only for the call.
        let _written = WrittenNameScope::enter_if(topic.source_name, topic.name);
        let ret = unsafe {
            (self
                .vtable
                .create_publisher
                .expect("rmw vtable: create_publisher"))(
                &node_view,
                // phase-406 W1 — the identity as ONE argument, in upstream's
                // position. Built here on the stack: it borrows the same two
                // pointers the two loose arguments did, so nothing changed about
                // their lifetime, only about how many arguments carry them.
                &generated::rmw_message_type_support_t {
                    type_name: type_ptr,
                    type_hash: hash_ptr,
                },
                topic_ptr,
                topic.domain_id,
                &qos_struct,
                &options,
                &mut view,
            )
        };
        if ret != NROS_RMW_RET_OK {
            return Err(refused_qos::create_error(
                ret,
                core::ptr::addr_of!(view) as usize,
            ));
        }
        if view.backend_data.is_null() {
            return Err(TransportError::PublisherCreationFailed);
        }
        pub_state.backend_data = view.backend_data;
        // issue 0814 — DERIVED from the vtable, never merely declared.
        //
        // The field is the same fact as `borrow_loaned_message` being
        // non-NULL — the header defines it as "the backend exposes the
        // loan_publish / commit_publish primitive" — and a fact with two
        // spellings drifts. It had drifted BOTH ways at once:
        //
        //  * UNDER-claim. Nothing wrote `true` anywhere outside a test.
        //    A C backend writes the field, but `RustBackendAdapter`'s
        //    generic `create_publisher_trampoline` cannot: it is generic
        //    over the Session and does not know which vtable it was
        //    registered under, so it writes only `backend_data`
        //    (`rust_adapter.rs:541-548`) and leaves the runtime's pre-zero
        //    (`:1951`) standing. That is not an oversight to fix in the
        //    trampoline; it is structural. So zenoh built with `lending` —
        //    whose vtable DOES fill all three loan slots
        //    (`nros-rmw-zenoh/src/lib.rs:427-432`) and whose loans work —
        //    reported that it cannot loan.
        //  * OVER-claim. A backend may write `true` with the slot NULL and
        //    be believed; the test stub at `:4390` does exactly that.
        //
        // Neither was doing damage YET, because nothing branches on the
        // field (every read is a copy into the C view or an accessor) —
        // dispatch keys on the slot at `:2760`. The damage is scheduled:
        // the moment anyone implements the branch the header promises,
        // zenoh's working loan path silently drops to the copy fallback.
        //
        // A backend that must refuse a loan for a PARTICULAR entity has not
        // lost anything — it returns `NROS_RMW_RET_UNSUPPORTED` from
        // `borrow_loaned_message` and `try_lend_slot` surfaces that as an
        // error. The per-entity answer belongs on the call, which is
        // consulted; not on a flag, which is not.
        pub_state.can_loan_messages = pub_state.vtable.borrow_loaned_message.is_some();
        // phase-393 W1 — say so when the backend granted something else, and
        // RETAIN the answer: `actual_qos()` is the accessor upstream's
        // `rmw_publisher_get_actual_qos` is, and the read-back used to be
        // logged and dropped, so nobody could ask.
        {
            let mut v = pub_state.make_view();
            let slot = pub_state.vtable.publisher_get_actual_qos;
            // SAFETY: the entity was created above and `v` describes it.
            pub_state.actual_qos =
                unsafe { granted_qos_of("publisher", topic.name, &qos_struct, &v, slot) };
            let _ = &mut v;
        }
        // Who created it, on the entity it names: the create call carries no
        // such field, so the runtime's own entities are reported here, once,
        // right after their create. A NULL slot leaves every entity the
        // application's; a failed mark is reported and the entity stands.
        if topic.runtime_created
            && let Some(slot) = pub_state.vtable.publisher_mark_runtime_created
        {
            let session_view = self.view_shared();
            let entity_view = pub_state.make_view();
            static SITE: StatusSite = StatusSite::new("publisher_mark_runtime_created");
            // SAFETY: both views describe live entities of this session.
            let _ = status_ok(unsafe { slot(&session_view, &entity_view) }, &SITE);
        }
        Ok(pub_state)
    }

    /// Issue 2956 -- through the backend's `publish_on_demand` slot, with the
    /// topic's key parts marshalled on the stack for the call; a NULL slot
    /// publishes through `publish`, since `create_publisher` then never
    /// asked for an on-demand publisher.
    fn publish_on_demand(
        &self,
        publisher: &CffiPublisher,
        topic: &TopicInfo<'_>,
        data: &[u8],
    ) -> Result<(), TransportError> {
        let Some(slot) = self.vtable.publish_on_demand else {
            return Publisher::publish_raw(publisher, data);
        };
        publisher.poll_status_events();
        let mut name_buf = [0u8; NAME_BUF_LEN];
        let mut type_buf = [0u8; NAME_BUF_LEN];
        let mut hash_buf = [0u8; HASH_BUF_LEN];
        let topic_ptr = to_c_str(topic.name, &mut name_buf);
        let type_ptr = to_c_str(topic.type_name, &mut type_buf);
        let hash_ptr = to_c_str(topic.type_hash, &mut hash_buf);
        let session_view = self.view_shared();
        let pub_view = publisher.view_shared();
        // SAFETY: both views describe live entities of this session, and every
        // pointer handed over outlives the call.
        let ret = unsafe {
            slot(
                &session_view,
                &pub_view,
                &generated::rmw_message_type_support_t {
                    type_name: type_ptr,
                    type_hash: hash_ptr,
                },
                topic_ptr,
                topic.domain_id,
                generated::rmw_byte_span_t {
                    data: data.as_ptr(),
                    len: data.len(),
                },
            )
        };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }

    fn create_subscription(
        &mut self,
        topic: &TopicInfo,
        qos: QoSProfile,
    ) -> Result<CffiSubscription, TransportError> {
        let mut hash_buf = [0u8; HASH_BUF_LEN];
        let hash_ptr = to_c_str(topic.type_hash, &mut hash_buf);
        // issue 1973 — see `create_publisher`.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Subscription,
            topic.name,
            qos,
        );
        let qos_struct = NrosRmwQos::try_from(qos)?;
        // Phase 231 (RFC-0038) / phase-301 (issue 0240) — the receive-buffer
        // size hint travels in the options struct so a size-classing backend
        // can route its receive storage. A hint, not a policy: oversize
        // saturates.
        let options = rmw_subscription_options_t {
            rx_buffer_hint: topic.rx_buffer_hint.min(u32::MAX as usize) as u32,
            // phase-519 W3 — the declared arrival rate (RFC-0074).
            arrival_rate_mhz: topic.arrival_rate_mhz,
            // GitHub #7325 -- a companion subscription must reach the backend as
            // one; carried as the present bit plus the Data ID, and (GitHub
            // #7719) the plain bit.
            e2e_companion: e2e_companion_to_c(topic.companion_data_id)
                | if topic.companion_data_id.is_some() && topic.companion_plain {
                    NROS_RMW_E2E_COMPANION_PLAIN as u32
                } else {
                    0
                },
            // GitHub #7719 -- the bound its backend judges each frame against.
            e2e_max_latency_ms: topic.companion_max_latency_ms.unwrap_or(0),
            // GitHub #7695 -- where the publishers are; a backend may ignore it.
            locality: topic.locality.to_u8(),
            _reserved: [0u8; 3],
        };

        let mut sub_state = CffiSubscription {
            vtable: self.vtable,
            companion: None,
            topic_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            qos: qos_struct,
            actual_qos: qos_unknown_c(),
            can_loan_messages: false,
            backend_data: core::ptr::null_mut(),
            supports_in_place: false,
            pending_status: None,
            refused_len: None,
            polled_events: [const { Cell::new(None) }; SUB_EVENT_KINDS.len()],
            polling_events: Cell::new(false),
            entity_waker: WakerSlot::new(),
        };
        let topic_ptr = to_c_str(topic.name, &mut sub_state.topic_name_buf);
        let type_ptr = to_c_str(topic.type_name, &mut sub_state.type_name_buf);

        let mut view = NrosRmwSubscription {
            topic_name: topic_ptr,
            type_name: type_ptr,
            qos: qos_struct,
            can_loan_messages: false,
            _reserved: [0u8; 7],
            backend_data: core::ptr::null_mut(),
        };
        // Phase 376 W5/B1 — the entity is created ON ITS NODE. `session_view`
        // must outlive the call: `node_view` points the node's `session` field
        // at it.
        let mut session_view = self.make_view();
        let node_view = self.node_slot(topic.node_name, topic.namespace, &mut session_view)?;
        // The written spelling, for a recording backend behind the vtable; see
        // `written_name`. Staged only for the call.
        let _written = WrittenNameScope::enter_if(topic.source_name, topic.name);
        // The topic and type the code declared, for a subscription moved onto
        // its companion topic; read by a recording backend only.
        let _companion_of = CompanionOfScope::enter(topic.name, topic.companion_of);
        let create = self
            .vtable
            .create_subscription
            .expect("rmw vtable: create_subscription");
        // phase-406 W1 — the identity as ONE argument, in upstream's position.
        // Built here on the stack: it borrows the same two pointers the two
        // loose arguments did, so nothing changed about their lifetime, only
        // about how many arguments carry them.
        let type_support = generated::rmw_message_type_support_t {
            type_name: type_ptr,
            type_hash: hash_ptr,
        };
        let ret = unsafe {
            create(
                &node_view,
                &type_support,
                topic_ptr,
                topic.domain_id,
                &qos_struct,
                &options,
                &mut view,
            )
        };
        // GitHub #7351 -- a backend that does not verify companion frames
        // refuses the subscription, and it MUST (`rmw_entity.h`): opened as an
        // ordinary one it would hand back frames nobody unwraps. So this layer
        // takes the verification: the backend opens the companion topic as an
        // ordinary subscription, and every take below unwraps and verifies.
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        let ret = match topic.companion_data_id {
            Some(data_id) if ret == NROS_RMW_RET_UNSUPPORTED => {
                let plain_options = rmw_subscription_options_t {
                    e2e_companion: 0,
                    e2e_max_latency_ms: 0,
                    ..options
                };
                view.backend_data = core::ptr::null_mut();
                let ret = unsafe {
                    create(
                        &node_view,
                        &type_support,
                        topic_ptr,
                        topic.domain_id,
                        &qos_struct,
                        &plain_options,
                        &mut view,
                    )
                };
                if ret == NROS_RMW_RET_OK {
                    sub_state.companion = Some(alloc::boxed::Box::new(
                        nros_rmw::companion::CompanionReceiver::new(
                            data_id,
                            topic.name,
                            topic.companion_max_latency_ms,
                            topic.companion_plain,
                        ),
                    ));
                }
                ret
            }
            _ => ret,
        };
        if ret != NROS_RMW_RET_OK {
            return Err(refused_qos::create_error(
                ret,
                core::ptr::addr_of!(view) as usize,
            ));
        }
        if view.backend_data.is_null() {
            return Err(TransportError::SubscriberCreationFailed);
        }
        sub_state.backend_data = view.backend_data;
        // issue 0814 — the receive-side twin, derived from its own slot for
        // the same reason as the publisher above. `take_loaned_message` is
        // NULL in every backend we ship, so this is `false` everywhere today
        // — but now it is false BECAUSE no backend fills the slot, which is
        // checkable, rather than because nobody remembered to write it.
        sub_state.can_loan_messages = sub_state.vtable.take_loaned_message.is_some();
        // The SIXTH read-back, and the one that was never dispatched. Issue
        // 1327 wired the publisher and the four service/client directions;
        // `subscription_get_actual_qos` was filled by cyclonedds and uORB and
        // called by nobody, so a subscription — the entity whose reliability
        // downgrade is the classic "why is nothing arriving" — was the one
        // that could not answer.
        {
            let mut v = sub_state.make_view();
            let slot = sub_state.vtable.subscription_get_actual_qos;
            // SAFETY: the entity was created above and `v` describes it.
            sub_state.actual_qos =
                unsafe { granted_qos_of("subscription", topic.name, &qos_struct, &v, slot) };
            let _ = &mut v;
        }
        // Phase 231 (RFC-0038) — cache the in-place capability once.
        // The capability is the CONJUNCTION of the probe and the slot that
        // would serve it (issue 0781). The probe alone was the whole answer,
        // so a backend answering true with a NULL `process_raw_in_place` chose
        // the in-place dispatch path and then failed every take; and the slot
        // alone cannot answer, because `RustBackendAdapter::<R>::VTABLE` is a
        // `const` that installs `process_raw_in_place` for every `R` while the
        // Rust-side answer is a runtime method (zenoh true, metadata false
        // behind the same nullity). Neither mechanism subsumes the other.
        sub_state.supports_in_place = sub_state.vtable.process_raw_in_place.is_some()
            && match sub_state.vtable.subscription_supports_in_place {
                Some(f) => {
                    let mut v = sub_state.make_view();
                    // Phase 376 W3.d step A — a backend that FAILS the probe is not
                    // one that supports in-place: both answer false, but only one of
                    // them is an error, and the status now says which.
                    let mut supports = false;
                    let rc = unsafe { f(&mut v, &mut supports) };
                    static SITE: StatusSite = StatusSite::new("subscription_supports_in_place");
                    status_ok(rc, &SITE) && supports
                }
                None => false,
            };
        // GitHub #7351 -- a frame this layer verifies is unwrapped into the
        // caller's buffer, so it cannot be handed out in place.
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        if sub_state.companion.is_some() {
            sub_state.supports_in_place = false;
        }
        // See `create_publisher`.
        if topic.runtime_created
            && let Some(slot) = sub_state.vtable.subscription_mark_runtime_created
        {
            let session_view = self.view_shared();
            let entity_view = sub_state.make_view();
            static SITE: StatusSite = StatusSite::new("subscription_mark_runtime_created");
            // SAFETY: both views describe live entities of this session.
            let _ = status_ok(unsafe { slot(&session_view, &entity_view) }, &SITE);
        }
        Ok(sub_state)
    }

    fn create_service(
        &mut self,
        service: &ServiceInfo,
        qos: QoSProfile,
    ) -> Result<CffiService, TransportError> {
        // issue 1973 — see `create_publisher`.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Service,
            service.name,
            qos,
        );
        let qos_struct = NrosRmwQos::try_from(qos)?;
        let mut hash_buf = [0u8; HASH_BUF_LEN];
        let hash_ptr = to_c_str(service.type_hash, &mut hash_buf);

        let mut srv_state = CffiService {
            vtable: self.vtable,
            service_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::null_mut(),
            // Both overwritten with the backend's answers below, once the
            // entity exists. An absence until then, never the request.
            request_qos: qos_unknown_c(),
            response_qos: qos_unknown_c(),
            refused_len: None,
            entity_waker: WakerSlot::new(),
            request_info: ServiceRequestInfo::NOT_REPORTED,
        };
        let svc_ptr = to_c_str(service.name, &mut srv_state.service_name_buf);
        let type_ptr = to_c_str(service.type_name, &mut srv_state.type_name_buf);

        let mut view = NrosRmwService {
            service_name: svc_ptr,
            type_name: type_ptr,
            _reserved: [0u8; 8],
            backend_data: core::ptr::null_mut(),
        };
        // Phase 376 W5/B1 — see `create_publisher`.
        let mut session_view = self.make_view();
        let node_view = self.node_slot(service.node_name, service.namespace, &mut session_view)?;
        // The written spelling, for a recording backend behind the vtable; see
        // `written_name`. Staged only for the call.
        let _written = WrittenNameScope::enter_if(service.source_name, service.name);
        let ret = unsafe {
            (self
                .vtable
                .create_service
                .expect("rmw vtable: create_service"))(
                &node_view,
                // phase-406 W1 — see the publisher site. A SERVICE type support
                // is its own type: upstream keeps `rosidl_service_type_support_t`
                // distinct from the message form, and collapsing them here would
                // let a service type be passed where a message type is required
                // with no diagnostic.
                &generated::rmw_service_type_support_t {
                    type_name: type_ptr,
                    type_hash: hash_ptr,
                },
                svc_ptr,
                service.domain_id,
                &qos_struct,
                // GitHub #7695 -- where the far ends are; a backend may ignore it.
                &generated::rmw_service_options_t {
                    locality: service.locality.to_u8(),
                    _reserved: [0u8; 7],
                },
                &mut view,
            )
        };
        if ret != NROS_RMW_RET_OK {
            return Err(refused_qos::create_error(
                ret,
                core::ptr::addr_of!(view) as usize,
            ));
        }
        if view.backend_data.is_null() {
            return Err(TransportError::ServiceServerCreationFailed);
        }
        srv_state.backend_data = view.backend_data;
        // issue 1327 — the service half of the publisher site above.
        //
        // `create_service` takes ONE profile and builds TWO endpoints from it,
        // and `rmw_service_t` has no `qos` field, so the granted per-direction
        // profile is observable through these slots and nowhere else. Both are
        // read: the request endpoint and the response endpoint negotiate
        // against different peers and may be granted different things.
        {
            let mut v = srv_state.make_view();
            let req = srv_state.vtable.service_request_subscription_get_actual_qos;
            let resp = srv_state.vtable.service_response_publisher_get_actual_qos;
            // SAFETY: the entity was created above and `v` describes it.
            unsafe {
                srv_state.request_qos = granted_qos_of(
                    "service request subscription",
                    service.name,
                    &qos_struct,
                    &v,
                    req,
                );
                srv_state.response_qos = granted_qos_of(
                    "service response publisher",
                    service.name,
                    &qos_struct,
                    &v,
                    resp,
                );
            }
            let _ = &mut v;
        }
        // See `create_publisher`.
        if service.runtime_created
            && let Some(slot) = srv_state.vtable.service_mark_runtime_created
        {
            let session_view = self.view_shared();
            let entity_view = srv_state.make_view();
            static SITE: StatusSite = StatusSite::new("service_mark_runtime_created");
            // SAFETY: both views describe live entities of this session.
            let _ = status_ok(unsafe { slot(&session_view, &entity_view) }, &SITE);
        }
        Ok(srv_state)
    }

    fn create_client(
        &mut self,
        service: &ServiceInfo,
        qos: QoSProfile,
    ) -> Result<CffiClient, TransportError> {
        // issue 1973 — see `create_publisher`.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Service,
            service.name,
            qos,
        );
        let qos_struct = NrosRmwQos::try_from(qos)?;
        let mut hash_buf = [0u8; HASH_BUF_LEN];
        let hash_ptr = to_c_str(service.type_hash, &mut hash_buf);

        let mut cli_state = CffiClient {
            vtable: self.vtable,
            service_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::null_mut(),
            // Both overwritten with the backend's answers below, once the
            // entity exists. An absence until then, never the request.
            request_qos: qos_unknown_c(),
            response_qos: qos_unknown_c(),
            refused_len: None,
            entity_waker: WakerSlot::new(),
            response_info: ServiceRequestInfo::NOT_REPORTED,
        };
        let svc_ptr = to_c_str(service.name, &mut cli_state.service_name_buf);
        let type_ptr = to_c_str(service.type_name, &mut cli_state.type_name_buf);

        let mut view = NrosRmwClient {
            service_name: svc_ptr,
            type_name: type_ptr,
            _reserved: [0u8; 8],
            backend_data: core::ptr::null_mut(),
        };
        // Phase 376 W5/B1 — see `create_publisher`.
        let mut session_view = self.make_view();
        let node_view = self.node_slot(service.node_name, service.namespace, &mut session_view)?;
        // The written spelling, for a recording backend behind the vtable; see
        // `written_name`. Staged only for the call.
        let _written = WrittenNameScope::enter_if(service.source_name, service.name);
        let ret = unsafe {
            (self
                .vtable
                .create_client
                .expect("rmw vtable: create_client"))(
                &node_view,
                // phase-406 W1 — see the publisher site. A SERVICE type support
                // is its own type: upstream keeps `rosidl_service_type_support_t`
                // distinct from the message form, and collapsing them here would
                // let a service type be passed where a message type is required
                // with no diagnostic.
                &generated::rmw_service_type_support_t {
                    type_name: type_ptr,
                    type_hash: hash_ptr,
                },
                svc_ptr,
                service.domain_id,
                &qos_struct,
                // GitHub #7695 -- where the service is; a backend may ignore it.
                &generated::rmw_client_options_t {
                    locality: service.locality.to_u8(),
                    _reserved: [0u8; 7],
                },
                &mut view,
            )
        };
        if ret != NROS_RMW_RET_OK {
            return Err(refused_qos::create_error(
                ret,
                core::ptr::addr_of!(view) as usize,
            ));
        }
        if view.backend_data.is_null() {
            return Err(TransportError::ServiceClientCreationFailed);
        }
        cli_state.backend_data = view.backend_data;
        // issue 1327 — the client half; see `create_service` for why both
        // directions are read.
        {
            let mut v = cli_state.make_view();
            let req = cli_state.vtable.client_request_publisher_get_actual_qos;
            let resp = cli_state.vtable.client_response_subscription_get_actual_qos;
            // SAFETY: the entity was created above and `v` describes it.
            unsafe {
                cli_state.request_qos = granted_qos_of(
                    "client request publisher",
                    service.name,
                    &qos_struct,
                    &v,
                    req,
                );
                cli_state.response_qos = granted_qos_of(
                    "client response subscription",
                    service.name,
                    &qos_struct,
                    &v,
                    resp,
                );
            }
            let _ = &mut v;
        }
        // See `create_publisher`.
        if service.runtime_created
            && let Some(slot) = cli_state.vtable.client_mark_runtime_created
        {
            let session_view = self.view_shared();
            let entity_view = cli_state.make_view();
            static SITE: StatusSite = StatusSite::new("client_mark_runtime_created");
            // SAFETY: both views describe live entities of this session.
            let _ = status_ok(unsafe { slot(&session_view, &entity_view) }, &SITE);
        }
        Ok(cli_state)
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if self.backend_data.is_null() {
            return Ok(());
        }
        // Phase 376 W5/B1 — hand the node slots back BEFORE the backend loses
        // its session state. A static table that is never reclaimed would let a
        // long-running image that opens and closes sessions exhaust it.
        let mut view = self.make_view();
        release_session_nodes(self.backend_data as usize, self.vtable, &mut view);
        let ret = unsafe {
            (self
                .vtable
                .destroy_session
                .expect("rmw vtable: destroy_session"))(&mut view)
        };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        self.backend_data = core::ptr::null_mut();
        Ok(())
    }

    fn drive_io(&mut self, timeout_ms: i32) -> Result<(), TransportError> {
        let mut view = self.make_view();
        let ret =
            unsafe { (self.vtable.drive_io.expect("rmw vtable: drive_io"))(&mut view, timeout_ms) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }

    fn next_deadline_ms(&self) -> Option<u32> {
        let f = self.vtable.next_deadline_ms?;
        // SAFETY: build a transient `&self`-only view of the session
        // fields the C side may inspect; matches the layout `make_view`
        // produces but doesn't require `&mut self`.
        let view = NrosRmwSession {
            node_name: self.node_name_buf.as_ptr().cast(),
            namespace_: self.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        };
        // Phase 376 W3.d step A — the trait returns `Option<u32>` and has no
        // error channel, so a FAILING probe maps to `None` here. That is the
        // same answer a quiet link gives, but it is now a decision rather than
        // the arithmetic of a negative sentinel — and the backend can at least
        // distinguish the two on its side of the seam.
        let mut out_ms: u32 = 0;
        let mut has_deadline = false;
        let ret = unsafe { f(&view as *const _, &mut out_ms, &mut has_deadline) };
        static SITE: StatusSite = StatusSite::new("next_deadline_ms");
        if !status_ok(ret, &SITE) || !has_deadline {
            return None;
        }
        Some(out_ms)
    }

    unsafe fn set_wake_callback(
        &mut self,
        cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
        ctx: *mut core::ffi::c_void,
    ) {
        let Some(f) = self.vtable.set_wake_callback else {
            return;
        };
        let mut view = NrosRmwSession {
            node_name: self.node_name_buf.as_ptr().cast(),
            namespace_: self.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        };
        // SAFETY: vtable trampoline owns the install/clear; result is
        // ignored — best-effort.
        let _ = unsafe { f(&mut view as *mut _, cb, ctx) };
    }

    unsafe fn set_link_callback(
        &mut self,
        cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
        ctx: *mut core::ffi::c_void,
    ) -> bool {
        let Some(f) = self.vtable.set_link_callback else {
            return false;
        };
        let mut view = NrosRmwSession {
            node_name: self.node_name_buf.as_ptr().cast(),
            namespace_: self.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        };
        // SAFETY: the caller's contract on `cb` and `ctx` is the slot's; the
        // view is live for the call. Any answer but OK means the backend does
        // not tell the two apart, which is what `false` says.
        let rc = unsafe { f(&mut view as *mut _, cb, ctx) };
        rc == NROS_RMW_RET_OK
    }

    fn supports_wake_callback(&self) -> bool {
        // Phase 130.4 — the vtable slot's presence is the truthful
        // signal. Poll-only backends (XRCE-DDS-Client, current dust-DDS
        // shim) leave the slot NULL; only backends with an async wake
        // source fill it. Cyclone DOES fill it (`vtable.cpp:322`) and
        // backs it with a real `dds_set_listener` / `on_data_available`
        // firing on a Cyclone worker thread — this comment named it
        // poll-only long after that landed, which is misleading for
        // exactly the reader asking whether their lane gets async wakes.
        //
        // phase-521 W4 (RFC-0113 D4) — unless the backend states its
        // readiness: then the slot can be present on a session whose
        // transport has no notification (XRCE over a board's custom
        // transport, or over a stack with a descriptor instead), and only the
        // stated kind says whether an arrival will ever call it.
        if self.vtable.readiness_source.is_some() {
            return self.readiness_source() == nros_rmw::ReadinessSource::Notify;
        }
        self.vtable.set_wake_callback.is_some()
    }

    /// phase-521 W3 (RFC-0113 D4) — forward to the backend's
    /// `readiness_source` slot. A NULL slot keeps the trait's inference from
    /// `set_wake_callback`'s presence; a slot that FAILS, or answers a kind
    /// this runtime does not know, reads as `None`, which the runtime refuses
    /// at open (RFC-0113 D5) rather than parking on a handle nobody vouched for.
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        let Some(f) = self.vtable.readiness_source else {
            return if self.supports_wake_callback() {
                nros_rmw::ReadinessSource::Notify
            } else {
                nros_rmw::ReadinessSource::None
            };
        };
        let view = NrosRmwSession {
            node_name: self.node_name_buf.as_ptr().cast(),
            namespace_: self.namespace_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        };
        let mut kind: u8 = 0;
        let mut handle: i32 = -1;
        // SAFETY: a transient read-only view, as `next_deadline_ms` builds.
        let ret = unsafe { f(&view as *const _, &mut kind, &mut handle) };
        if ret != NROS_RMW_RET_OK {
            return nros_rmw::ReadinessSource::None;
        }
        match kind as i32 {
            generated::NROS_RMW_READINESS_NOTIFY => nros_rmw::ReadinessSource::Notify,
            generated::NROS_RMW_READINESS_WAITABLE if !handle.is_negative() => {
                nros_rmw::ReadinessSource::Waitable(handle)
            }
            _ => nros_rmw::ReadinessSource::None,
        }
    }

    /// phase-467 Row 8 — forward to the backend's graph-change slot; NULL
    /// means UNSUPPORTED.
    ///
    /// **This is the CONSUMER the slot never had.** It was declared in
    /// phase-376 W4 and read by nothing for five phases, so
    /// `check-rmw-slot-producers` classified it `inert` and a family entry
    /// carried the reason. Both real backends already received the graph-change
    /// edge and discarded the discrimination — one line each — which is why the
    /// expensive half of closing this was never the backends.
    ///
    /// NULL surfaces `Unsupported` rather than `Ok(())`, for the same reason
    /// the eleven enumeration slots do: accepting a callback that will never
    /// fire is the silent difference RFC-0089 Part I refuses, and it is what
    /// "hand back a guard condition nothing triggers" would look like from the
    /// caller's side.
    unsafe fn set_graph_change_callback(
        &mut self,
        callback: Option<unsafe extern "C" fn(user_data: *const core::ffi::c_void, count: usize)>,
        user_data: *const core::ffi::c_void,
    ) -> Result<(), TransportError> {
        let Some(f) = self.vtable.node_get_graph_guard_condition else {
            return Err(TransportError::Unsupported);
        };
        let mut view = self.make_view();
        // SAFETY: the slot takes a `rmw_session_t *`, and the view carries the
        // backend data pointer the trampoline reads. The callback/user_data
        // lifetime contract is the caller's (see the trait's `# Safety`).
        let rc = unsafe { f(&mut view as *mut NrosRmwSession, callback, user_data) };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    /// phase-381 W5/W6 — forward to the backend's slot; NULL means UNSUPPORTED.
    ///
    /// Without this the graph slots were unreachable for every C backend: the
    /// trait default returns `Unsupported`, so a wired slot — cyclone's, as of
    /// W5 — would never be called and would look implemented while being dead
    /// code. That is exactly the "a slot exists, therefore it works"
    /// overstatement issue 0800 measured, one layer above where 0800 found it.
    ///
    /// NULL surfaces `Unsupported` rather than an empty enumeration, which is
    /// W6's requirement: a backend with no graph (uORB) must say "cannot tell
    /// you", not "nothing is there".
    fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), TransportError> {
        let Some(f) = self.vtable.get_node_names else {
            return Err(TransportError::Unsupported);
        };
        // The C visitor gets a pointer to this closure as its `ctx`; the
        // trampoline below turns the borrowed C strings back into `&str`.
        // `&view`, not `&mut`: the slot takes a `const rmw_session_t *`.
        let view = self.make_view();
        let mut cb: &mut dyn FnMut(&str, &str, Option<&str>) -> bool = visit;
        let rc = unsafe {
            f(
                &view as *const NrosRmwSession,
                generated::rmw_node_visitor_t {
                    visit: Some(node_visit_trampoline),
                    ctx: &mut cb as *mut _ as *mut core::ffi::c_void,
                },
            )
        };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    /// phase-381 / issue 0903 — the REST of the graph family.
    ///
    /// W5 added `get_node_names` here and stopped, which made this the same
    /// defect one method wide: every other graph call fell through to the trait
    /// default and returned `Unsupported`, so the zenoh backend — which reaches
    /// the runtime through this vtable — answered node names and NOTHING else.
    /// Measured against a live `rmw_zenoh_cpp` talker: node enumeration worked
    /// and `get_topic_names_and_types` returned empty, because the entity query
    /// was never even STARTED.
    ///
    /// Fixing one method of eleven is how the first version passed every unit
    /// test in the phase.
    fn get_topic_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), TransportError> {
        let Some(f) = self.vtable.get_topic_names_and_types else {
            return Err(TransportError::Unsupported);
        };
        let view = self.make_view();
        let mut cb: &mut dyn FnMut(&str, &[&str]) -> bool = visit;
        let rc = unsafe {
            f(
                &view as *const NrosRmwSession,
                false,
                generated::rmw_names_and_types_visitor_t {
                    visit: Some(names_and_types_visit_trampoline),
                    ctx: &mut cb as *mut _ as *mut core::ffi::c_void,
                },
            )
        };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    /// phase-381 W4, wired here by the live acceptance run.
    ///
    /// The zenoh shim implemented this and `get_endpoint_info_by_topic` all
    /// along; `CffiSession` never dispatched them, so both fell through to the
    /// trait default and every caller got `Unsupported`. That is issue 0903's
    /// third defect for the SIX slots the 0903 fix did not cover — it wired the
    /// five that had a failing symptom in front of it and left these, and
    /// `check-rmw-slot-producers` calls them `produced` either way because it
    /// asks whether a slot has a producer, not whether anything reaches it.
    ///
    /// Found by `graph_interop.rs` on its first run against a real peer, which
    /// is the only place it could have been found.
    fn get_names_and_types_by_node(
        &mut self,
        kind: GraphEntityKind,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), TransportError> {
        // The four slots do NOT share a signature: the publisher and subscriber
        // forms take `no_demangle`, the service and client forms do not. That
        // asymmetry is upstream's (`rmw_get_service_names_and_types_by_node`
        // has no demangle argument), and RFC-0054 makes the C headers the SSoT,
        // so it is mirrored rather than smoothed over — which is why this is
        // two calls instead of one `match` producing a function pointer.
        let mut name_buf = [0u8; GRAPH_NAME_CAP];
        let mut ns_buf = [0u8; GRAPH_NAME_CAP];
        if node_name.len() >= GRAPH_NAME_CAP || node_namespace.len() >= GRAPH_NAME_CAP {
            return Err(TransportError::BufferTooSmall);
        }
        name_buf[..node_name.len()].copy_from_slice(node_name.as_bytes());
        ns_buf[..node_namespace.len()].copy_from_slice(node_namespace.as_bytes());

        let view = self.make_view();
        let mut cb: &mut dyn FnMut(&str, &[&str]) -> bool = visit;
        let ctx = &mut cb as *mut _ as *mut core::ffi::c_void;
        let name = name_buf.as_ptr() as *const core::ffi::c_char;
        let ns = ns_buf.as_ptr() as *const core::ffi::c_char;

        let rc = match kind {
            GraphEntityKind::Publisher | GraphEntityKind::Subscriber => {
                let slot = if matches!(kind, GraphEntityKind::Publisher) {
                    self.vtable.get_publisher_names_and_types_by_node
                } else {
                    self.vtable.get_subscriber_names_and_types_by_node
                };
                let Some(f) = slot else {
                    return Err(TransportError::Unsupported);
                };
                unsafe {
                    f(
                        &view as *const NrosRmwSession,
                        name,
                        ns,
                        false,
                        generated::rmw_names_and_types_visitor_t {
                            visit: Some(names_and_types_visit_trampoline),
                            ctx,
                        },
                    )
                }
            }
            GraphEntityKind::Service | GraphEntityKind::Client => {
                let slot = if matches!(kind, GraphEntityKind::Service) {
                    self.vtable.get_service_names_and_types_by_node
                } else {
                    self.vtable.get_client_names_and_types_by_node
                };
                let Some(f) = slot else {
                    return Err(TransportError::Unsupported);
                };
                unsafe {
                    f(
                        &view as *const NrosRmwSession,
                        name,
                        ns,
                        generated::rmw_names_and_types_visitor_t {
                            visit: Some(names_and_types_visit_trampoline),
                            ctx,
                        },
                    )
                }
            }
        };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    /// The endpoints on a topic — see [`Self::get_names_and_types_by_node`] for
    /// why this was unreachable until the live run.
    fn get_endpoint_info_by_topic(
        &mut self,
        publishers: bool,
        topic_name: &str,
        visit: &mut dyn FnMut(&GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), TransportError> {
        let slot = if publishers {
            self.vtable.get_publishers_info_by_topic
        } else {
            self.vtable.get_subscriptions_info_by_topic
        };
        let Some(f) = slot else {
            return Err(TransportError::Unsupported);
        };
        let mut topic_buf = [0u8; GRAPH_NAME_CAP];
        if topic_name.len() >= GRAPH_NAME_CAP {
            return Err(TransportError::BufferTooSmall);
        }
        topic_buf[..topic_name.len()].copy_from_slice(topic_name.as_bytes());

        let view = self.make_view();
        let mut cb: &mut dyn FnMut(&GraphEndpointInfo<'_>) -> bool = visit;
        let rc = unsafe {
            f(
                &view as *const NrosRmwSession,
                topic_buf.as_ptr() as *const core::ffi::c_char,
                false,
                generated::rmw_topic_endpoint_info_visitor_t {
                    visit: Some(endpoint_info_visit_trampoline),
                    ctx: &mut cb as *mut _ as *mut core::ffi::c_void,
                },
            )
        };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    fn get_service_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), TransportError> {
        let Some(f) = self.vtable.get_service_names_and_types else {
            return Err(TransportError::Unsupported);
        };
        let view = self.make_view();
        let mut cb: &mut dyn FnMut(&str, &[&str]) -> bool = visit;
        let rc = unsafe {
            f(
                &view as *const NrosRmwSession,
                generated::rmw_names_and_types_visitor_t {
                    visit: Some(names_and_types_visit_trampoline),
                    ctx: &mut cb as *mut _ as *mut core::ffi::c_void,
                },
            )
        };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    fn count_publishers(&mut self, topic_name: &str) -> Result<usize, TransportError> {
        let Some(f) = self.vtable.count_publishers else {
            return Err(TransportError::Unsupported);
        };
        count_on_topic(&self.make_view(), f, topic_name)
    }

    fn count_subscribers(&mut self, topic_name: &str) -> Result<usize, TransportError> {
        let Some(f) = self.vtable.count_subscribers else {
            return Err(TransportError::Unsupported);
        };
        count_on_topic(&self.make_view(), f, topic_name)
    }

    /// Issue 1978 — upstream (Jazzy) `rmw_count_clients`. A NULL slot is
    /// `Unsupported`, never `Ok(0)`.
    fn count_clients(&mut self, service_name: &str) -> Result<usize, TransportError> {
        let Some(f) = self.vtable.count_clients else {
            return Err(TransportError::Unsupported);
        };
        count_on_topic(&self.make_view(), f, service_name)
    }

    /// Issue 1978 — upstream (Jazzy) `rmw_count_services`.
    fn count_services(&mut self, service_name: &str) -> Result<usize, TransportError> {
        let Some(f) = self.vtable.count_services else {
            return Err(TransportError::Unsupported);
        };
        count_on_topic(&self.make_view(), f, service_name)
    }

    fn ping_session(&mut self, timeout_ms: i32) -> Result<(), TransportError> {
        // Phase 124.F.1 — forward to the backend's vtable slot when
        // available; NULL surfaces `Unsupported` to the caller (no
        // implicit emulation — backends without a wire-level
        // round-trip can't probe honestly).
        let Some(f) = self.vtable.ping_session else {
            return Err(TransportError::Unsupported);
        };
        let mut view = self.make_view();
        let rc = unsafe { f(&mut view, timeout_ms) };
        if rc == NROS_RMW_RET_OK {
            Ok(())
        } else {
            Err(error_from_ret(rc))
        }
    }

    /// This session MULTIPLEXES: it has no QoS behaviour of its own, so it
    /// ROUTES the question to whichever backend registered, through
    /// `vtable.supported_qos_policies`, and answers what that backend said.
    ///
    /// nros-qos-mux: packages/rmw/cyclonedds packages/rmw/xrce packages/rmw/uorb
    ///
    /// # This used to be a union, and a union over-claims for every member
    ///
    /// Until issue 1329 the vtable had no slot to ask through, so this method
    /// returned the UNION of what any backend it routes to honours. phase-428
    /// W9 made that union DERIVED — every bit was claimed by a
    /// `nros-qos-honours:` site in one of the crates above — which caught
    /// `LIVELINESS_MANUAL_BY_NODE`, a bit advertised here and implemented by
    /// nobody (issue 1328), and did nothing about the shape itself. Measured
    /// 2026-09-11, before the slot:
    ///
    /// | policy | cyclonedds | xrce | uorb |
    /// | --- | --- | --- | --- |
    /// | reliability / durability / history / depth | yes | yes (to the Agent) | no |
    /// | deadline / lifespan | yes | no | no |
    /// | liveliness kind + lease | yes (AUTOMATIC, MANUAL_BY_TOPIC) | no | no |
    /// | avoid_ros_namespace_conventions | no | pub + sub only | no |
    ///
    /// Every `no` in that table was admitted here and then ignored downstream
    /// — the no-silent-downgrade contract broken one layer below where it is
    /// enforced. The answer is now the registered backend's own, read once at
    /// `open` (`read_supported_qos_policies`, cached in this session's
    /// `qos_policies` field); the union is gone and no second copy of it
    /// survives to drift.
    ///
    /// A backend that fills no slot has declared nothing, and this answers
    /// `NONE` for it — loudly, with one WARN at open. See the slot's header
    /// block for why the absence resolves that way rather than to a union.
    fn supported_qos_policies(&self) -> nros_rmw::QoSPolicyMask {
        self.qos_policies
    }
}

impl Drop for CffiSession {
    fn drop(&mut self) {
        if !self.backend_data.is_null() {
            let mut view = self.make_view();
            // Issue #6376 -- a session dropped without `close()` must hand its
            // node slots back too, exactly as `close()` does and in the same
            // order (nodes before the session). They are keyed by
            // `backend_data`, an ADDRESS: left claimed, they leak a static
            // table slot each, and the next session whose `backend_data` lands
            // at the same address (a reused allocation, or a backend that
            // hands out one constant) inherits them, so its `close()` calls
            // `destroy_node` on another session's dead node state.
            release_session_nodes(self.backend_data as usize, self.vtable, &mut view);
            unsafe {
                (self
                    .vtable
                    .destroy_session
                    .expect("rmw vtable: destroy_session"))(&mut view)
            };
        }
    }
}

// ============================================================================
// CffiPublisher
// ============================================================================

/// Publisher backed by a C vtable.
pub struct CffiPublisher {
    vtable: &'static NrosRmwVtable,
    topic_name_buf: [u8; NAME_BUF_LEN],
    type_name_buf: [u8; NAME_BUF_LEN],
    qos: NrosRmwQos,
    /// The profile the backend GRANTED, read back at create time.
    ///
    /// Not the request: `qos` above is what was asked for, this is what the
    /// entity runs, and every policy the backend could not report carries its
    /// `*_UNKNOWN` sentinel. `qos_unknown_c()` for a backend with no read-back
    /// slot at all — every policy an absence, which is the honest answer and
    /// is what [`nros_rmw::Publisher::actual_qos`] returns there.
    ///
    /// Read once at create rather than on every call: upstream's
    /// `rmw_*_get_actual_qos` is a property of the entity, and a slot that
    /// re-enters the backend would make an accessor a transport operation.
    actual_qos: NrosRmwQos,
    can_loan_messages: bool,
    backend_data: *mut c_void,
    /// Issue 1164 — callbacks the runtime serves by polling
    /// `publisher_take_event`, indexed by [`PUB_EVENT_KINDS`]. Empty on a
    /// backend that fills `publisher_event_init`; the registration goes
    /// straight through in that case.
    polled_events: [Cell<Option<PolledEventReg>>; PUB_EVENT_KINDS.len()],
    /// Re-entrancy guard for [`CffiPublisher::poll_status_events`]. A user
    /// callback is free to publish, and publishing polls — so the drain must
    /// not call itself. A `Cell`, not a lock: the entity is `!Sync` (it holds
    /// the backend's raw pointer), so there is no second thread to exclude,
    /// and a lock here would be one a backend listener could also want, which
    /// is the self-relock that hangs on POSIX and passes on Zephyr.
    polling_events: Cell<bool>,
}

impl CffiPublisher {
    fn make_view(&mut self) -> NrosRmwPublisher {
        NrosRmwPublisher {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        }
    }

    /// `make_view` from a shared borrow. The view is a by-value snapshot of
    /// this publisher's fields; the backend reads it and never writes through
    /// it, which is the same reasoning `has_data` uses one entity over.
    fn view_shared(&self) -> NrosRmwPublisher {
        NrosRmwPublisher {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        }
    }

    /// Issue 1164 — drain `publisher_take_event` for every kind this
    /// publisher has a registered callback for, and fire the callbacks.
    ///
    /// Called from the publisher's ordinary data path (`publish_raw`,
    /// `publish_streamed`, `assert_liveliness`), which is where the zenoh
    /// shim fires its own publisher-side events from. A publisher that stops
    /// publishing therefore stops polling — the same limitation zenoh has,
    /// and the reason `OfferedDeadlineMissed` is observed on the NEXT publish
    /// rather than at the instant the deadline lapsed.
    ///
    /// No callback is invoked while the backend holds anything: `take_event`
    /// copies the status out and returns, and only then is the user's
    /// callback called. Nothing here is re-entrant into the backend.
    fn poll_status_events(&self) {
        let Some(take) = self.vtable.publisher_take_event else {
            return;
        };
        if self.polling_events.replace(true) {
            return;
        }
        for (slot, kind) in PUB_EVENT_KINDS.iter().enumerate() {
            let Some(reg) = self.polled_events[slot].get() else {
                continue;
            };
            let cb = reg.cb;
            let view = self.view_shared();
            let mut payload = empty_event_payload();
            let mut taken = false;
            // SAFETY: `view` is a live snapshot of this publisher, `payload`
            // and `taken` are stack locals the slot writes through. The slot
            // writes `payload` only when it sets `taken`.
            let rc = unsafe { take(&view, event_kind_to_c(*kind), &mut payload, &mut taken) };
            static SITE: StatusSite = StatusSite::new("publisher_take_event");
            if !status_ok(rc, &SITE) || !taken {
                continue;
            }
            // SAFETY: `cb` and `user_ctx` were supplied together at
            // registration and the registrant keeps `user_ctx` alive for the
            // entity's lifetime (`nros-node`'s `EventRegs`). `payload` lives
            // to the end of this statement, which is the whole contract the
            // callback gets.
            unsafe { cb(event_kind_to_c(*kind), &payload, reg.user_ctx) };
        }
        self.polling_events.set(false);
    }

    /// Topic name. Result is the null-terminated string written at
    /// publisher creation; never re-resolved from the backend.
    pub fn topic_name(&self) -> &str {
        cstr_buf_to_str(&self.topic_name_buf)
    }

    /// Fully-qualified type name (`"std_msgs/msg/Int32"`).
    pub fn type_name(&self) -> &str {
        cstr_buf_to_str(&self.type_name_buf)
    }

    /// QoS used to create this publisher.
    pub fn qos(&self) -> NrosRmwQos {
        self.qos
    }

    /// `true` iff the backend exposes the publish loan primitive.
    /// Mirrors upstream `rmw_publisher_t::can_loan_messages`.
    pub fn can_loan_messages(&self) -> bool {
        self.can_loan_messages
    }

    /// Issue 1164 — record a callback the runtime will serve by polling
    /// `publisher_take_event`. Returns `Unsupported` when there is no poll
    /// slot either, or when `kind` is not a publisher-side kind.
    fn register_polled_event(
        &self,
        kind: nros_rmw::EventKind,
        cb: NrosRmwEventCallback,
        user_ctx: *mut c_void,
    ) -> Result<(), TransportError> {
        let Some(cb) = cb else {
            return Err(TransportError::Unsupported);
        };
        if self.vtable.publisher_take_event.is_none() {
            return Err(TransportError::Unsupported);
        }
        let Some(slot) = pub_event_slot(kind) else {
            return Err(TransportError::Unsupported);
        };
        self.polled_events[slot].set(Some(PolledEventReg { cb, user_ctx }));
        Ok(())
    }
}

/// Writable slot returned by
/// [`CffiPublisher::try_lend_slot`]. Holds the backend's raw buffer
/// and opaque token until `commit_slot` consumes it or `Drop` fires
/// ~~`pub_discard`~~.
#[cfg(feature = "lending")]
pub struct CffiSlot<'a> {
    buf: *mut u8,
    cap: usize,
    cursor: usize,
    token: *mut generated::rmw_loan_token_t,
    /// `None` after `commit_slot` consumes the slot — Drop skips the
    /// discard call in that case.
    publisher: Option<&'a CffiPublisher>,
}

#[cfg(feature = "lending")]
impl<'a> CffiSlot<'a> {
    /// Mark the actual bytes written before commit. Defaults to the
    /// full capacity; callers that write a shorter prefix MUST call
    /// `set_len` first.
    pub fn set_len(&mut self, len: usize) {
        debug_assert!(len <= self.cap);
        self.cursor = len.min(self.cap);
    }
}

#[cfg(feature = "lending")]
impl<'a> AsMut<[u8]> for CffiSlot<'a> {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: `buf` came from `pub_loan` with capacity `cap`. The
        // loan contract guarantees the slot stays valid until commit
        // or discard. The lifetime `'a` borrows the publisher so the
        // returned slice can't outlive the loan.
        unsafe { core::slice::from_raw_parts_mut(self.buf, self.cap) }
    }
}

#[cfg(feature = "lending")]
impl<'a> Drop for CffiSlot<'a> {
    fn drop(&mut self) {
        if self.publisher.is_none() {
            // commit_slot consumed the loan — nothing to release.
            return;
        }
        if let Some(p) = self.publisher
            && let Some(discard) = p.vtable.return_loaned_message_from_publisher
        {
            // Re-materialise the publisher view so the backend sees
            // the same `NrosRmwPublisher` shape it created the loan
            // against.
            let view = NrosRmwPublisher {
                topic_name: p.topic_name_buf.as_ptr().cast(),
                type_name: p.type_name_buf.as_ptr().cast(),
                qos: p.qos,
                can_loan_messages: p.can_loan_messages,
                _reserved: [0u8; 7],
                backend_data: p.backend_data,
            };
            // SAFETY: `token` came from a paired `pub_loan` on this
            // publisher and the publisher is still alive (lifetime
            // `'a` borrows it).
            let ret = unsafe { discard(&view, self.token) };
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "return_loaned_message_from_publisher failed with {}; the loan slot may be stranded",
                    ret
                );
            }
        }
    }
}

#[cfg(feature = "lending")]
impl nros_rmw::SlotLending for CffiPublisher {
    type Slot<'a> = CffiSlot<'a>;

    fn try_lend_slot(&self, len: usize) -> Result<Option<CffiSlot<'_>>, TransportError> {
        let Some(loan) = self.vtable.borrow_loaned_message else {
            // Issue 0814 (option 2) — a backend with no `borrow_loaned_message`
            // cannot lend, and that is a STATIC fact about this publisher's
            // vtable, the same in every build. So the answer is the same in
            // every build: a permanent `Unsupported`.
            //
            // There used to be a staging fallback here in `alloc` builds: a
            // `Box` + `Vec` per loan, encoded into exactly as the caller's own
            // buffer would have been, then `publish_raw` of it at commit. It
            // removed no copy and added an allocation pair per message, while
            // `can_loan_messages` (derived from this same slot) said `false` —
            // a loan API advertising a saving it did not make, and answering
            // differently with and without a heap.
            //
            // Not `Ok(None)`: every caller reads that as "no slot RIGHT NOW,
            // retry" (`LoanError::WouldBlock`, `loan_with_timeout` spinning its
            // whole budget), and no retry can
            // change a vtable. Not `LoanNotSupported` either: its doc bundles
            // "or the loan slot is currently in use", the transient reading.
            //
            // What a caller should do on seeing it: stop asking for a loan on
            // this publisher — `can_loan_messages` says so up front — and take
            // `publish_raw`, or `publish_streamed`, which needs no token, no
            // arena and no heap.
            let _ = len;
            return Err(TransportError::Unsupported);
        };
        let view = NrosRmwPublisher {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        };
        let mut slot = generated::rmw_mut_byte_span_t {
            data: core::ptr::null_mut(),
            capacity: 0,
            len: 0,
        };
        let mut out_token: *mut generated::rmw_loan_token_t = core::ptr::null_mut();
        // SAFETY: vtable contract — slot pointers stay valid until
        // commit / discard.
        let ret = unsafe { loan(&view, len, &mut slot, &mut out_token) };
        let (out_buf, out_cap) = (slot.data, slot.capacity);
        if ret == NROS_RMW_RET_WOULD_BLOCK || ret == NROS_RMW_RET_NO_DATA {
            return Ok(None);
        }
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        if out_buf.is_null() || out_cap < len {
            // Defensive: a buggy backend returned OK with a too-small
            // slot. Treat as transient.
            if let Some(discard) = self.vtable.return_loaned_message_from_publisher {
                // The loan is already being abandoned; a failure to hand it back
                // does not change what this function returns, but it is the
                // second fault in a row and worth a line.
                let ret = unsafe { discard(&view, out_token) };
                if ret != NROS_RMW_RET_OK {
                    nros_log::log_error!(
                        nros_log::get_logger("nros_rmw_cffi"),
                        "discarding an undersized loan also failed with {}",
                        ret
                    );
                }
            }
            return Ok(None);
        }
        Ok(Some(CffiSlot {
            buf: out_buf,
            cap: out_cap,
            cursor: len,
            token: out_token,
            publisher: Some(self),
        }))
    }

    fn commit_slot(&self, mut slot: CffiSlot<'_>) -> Result<(), TransportError> {
        // Cancel Drop's discard — we're committing, not abandoning.
        let publisher = slot
            .publisher
            .take()
            .ok_or(TransportError::InvalidArgument)?;
        debug_assert!(core::ptr::eq(publisher, self));
        let commit = self
            .vtable
            .publish_loaned_message
            .ok_or(TransportError::Unsupported)?;
        let view = NrosRmwPublisher {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        };
        let len = slot.cursor;
        let token = slot.token;
        // `slot` drops here without firing
        // `return_loaned_message_from_publisher` because `publisher` is `None`.
        let ret = unsafe { commit(&view, token, len) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Issue 0812 — the loan path across the C / C++ boundary, without a heap.
//
// `SlotLending` hands back a `CffiSlot`, which is a Rust value with a `Drop`
// impl. An FFI entry point has to keep that value alive between `_loan` and
// `_commit` / `_discard` and has nowhere to put it, so `nros-c` / `nros-cpp`
// each boxed one per loan: a `malloc` on the path whose whole purpose is to
// remove copies and, worse, a hard `alloc` dependency on a surface that a
// heap-free image is supposed to be able to use.
//
// None of that state has to cross the boundary. Commit and discard are handed
// the publisher back as a parameter, and the backend already minted a stable
// token of its own (there is no runtime-side loan since issue 0814 retired the
// staging fallback: a backend with no loan slot refuses). So the FFI
// layers pass the BACKEND's token straight through and store nothing at all.
//
// One implementation, not two: `commit_raw` / `discard_raw` rebuild the
// `CffiSlot` and delegate to `commit_slot` / `Drop`, so the loan lifecycle
// keeps exactly one body and cannot drift from the `SlotLending` path.
// ---------------------------------------------------------------------------
#[cfg(feature = "lending")]
impl CffiPublisher {
    /// Rebuild the [`CffiSlot`] describing an outstanding loan from its
    /// token, so the shared commit / discard bodies can run on it.
    ///
    /// `buf` and `cap` are only ever read by `as_mut` / `set_len`, neither of
    /// which runs on the commit or discard path (both hand `token` to the
    /// backend), so the rebuilt slot deliberately carries no buffer.
    ///
    /// # Safety
    /// `token` must be the token of a loan that is still outstanding on
    /// `self`, and the returned slot must be committed or dropped exactly
    /// once.
    unsafe fn slot_from_token(
        &self,
        token: *mut generated::rmw_loan_token_t,
        len: usize,
    ) -> CffiSlot<'_> {
        CffiSlot {
            buf: core::ptr::null_mut(),
            cap: len,
            cursor: len,
            token,
            publisher: Some(self),
        }
    }

    /// Allocation-free loan: reserve a slot and hand back the backend's own
    /// opaque token instead of a Rust value the caller would have to store.
    ///
    /// Returns `(buf, cap, token)`. `Ok(None)` means no slot is available
    /// right now — the same meaning `SlotLending::try_lend_slot` gives it.
    ///
    /// The loan stays outstanding until [`commit_raw`](Self::commit_raw) or
    /// [`discard_raw`](Self::discard_raw) consumes `token` — exactly one of
    /// them, exactly once. Callers that can hold a Rust value across the
    /// whole loan should use `SlotLending` instead and let `Drop` do it.
    pub fn try_lend_raw(
        &self,
        len: usize,
    ) -> Result<Option<(*mut u8, usize, *mut generated::rmw_loan_token_t)>, TransportError> {
        use nros_rmw::SlotLending as _;
        let Some(mut slot) = self.try_lend_slot(len)? else {
            return Ok(None);
        };
        let buf = slot.as_mut().as_mut_ptr();
        let cap = slot.as_mut().len();
        let token = slot.token;
        // Keep the loan outstanding — dropping the slot here would hand it
        // straight back to the backend.
        core::mem::forget(slot);
        Ok(Some((buf, cap, token)))
    }

    /// Commit a loan taken with [`try_lend_raw`](Self::try_lend_raw).
    ///
    /// `actual_len` is the number of bytes written. It reaches the backend's
    /// own commit, which is the layer that knows the slot's capacity and is
    /// responsible for clamping.
    ///
    /// # Safety
    /// `token` must come from a prior `try_lend_raw` on THIS publisher, must
    /// still be outstanding, and must not be used again after this call.
    pub unsafe fn commit_raw(
        &self,
        token: *mut generated::rmw_loan_token_t,
        actual_len: usize,
    ) -> Result<(), TransportError> {
        use nros_rmw::SlotLending as _;
        // SAFETY: forwarded from this function's own contract.
        let slot = unsafe { self.slot_from_token(token, actual_len) };
        self.commit_slot(slot)
    }

    /// Abandon a loan taken with [`try_lend_raw`](Self::try_lend_raw)
    /// without sending it.
    ///
    /// # Safety
    /// `token` must come from a prior `try_lend_raw` on THIS publisher, must
    /// still be outstanding, and must not be used again after this call.
    pub unsafe fn discard_raw(
        &self,
        token: *mut generated::rmw_loan_token_t,
    ) -> Result<(), TransportError> {
        // SAFETY: forwarded from this function's own contract. Dropping the
        // rebuilt slot is what fires the backend's discard.
        drop(unsafe { self.slot_from_token(token, 0) });
        Ok(())
    }
}

impl Publisher for CffiPublisher {
    type Error = TransportError;

    fn publish_raw(&self, data: &[u8]) -> Result<(), TransportError> {
        // Issue 1164 — the publisher's data path is its poll point for a
        // backend that fills `publisher_take_event`. No-op when nothing is
        // registered, and no-op for a backend that fills `*_event_init`.
        self.poll_status_events();
        let mut view = NrosRmwPublisher {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        };
        let ret = unsafe {
            (self.vtable.publish.expect("rmw vtable: publish"))(
                &mut view,
                // phase-406 W2 — by VALUE: a read span has nothing to report back.
                generated::rmw_byte_span_t {
                    data: data.as_ptr(),
                    len: data.len(),
                },
            )
        };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }

    unsafe fn publish_streamed(
        &self,
        size_cb: unsafe extern "C" fn(out_total_len: *mut usize, user_ctx: *mut core::ffi::c_void),
        chunk_cb: unsafe extern "C" fn(
            out_buf: *mut u8,
            cap: usize,
            out_written: *mut usize,
            user_ctx: *mut core::ffi::c_void,
        ),
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), TransportError> {
        // Phase 124.E.1+2 — vtable forwarder. If the backend exposes
        // `publish_streamed` natively, dispatch in one hop so the
        // callbacks land directly inside the backend's outbound
        // buffer (no staging copy). Otherwise fall back to the
        // `Publisher::publish_streamed` default body, which runs a
        // stack staging buffer + `publish_raw`.
        if let Some(f) = self.vtable.publish_streamed {
            // Issue 1164 — the native arm is a second publish path and needs
            // its own poll point. The staging fallback below does not: it
            // ends in `publish_raw`, which polls.
            self.poll_status_events();
            let mut view = NrosRmwPublisher {
                topic_name: self.topic_name_buf.as_ptr().cast(),
                type_name: self.type_name_buf.as_ptr().cast(),
                qos: self.qos,
                can_loan_messages: self.can_loan_messages,
                _reserved: [0u8; 7],
                backend_data: self.backend_data,
            };
            // Generated slot takes nullable callbacks; ours are live fn pointers.
            let ret = unsafe { f(&mut view, Some(size_cb), Some(chunk_cb), user_ctx) };
            if ret != NROS_RMW_RET_OK {
                return Err(error_from_ret(ret));
            }
            return Ok(());
        }
        // Inlined staging-buffer fallback. Mirrors the trait default
        // body so the override doesn't recurse through dynamic
        // dispatch — the default body would resolve back to this
        // function and deadlock.
        const STAGE_CAP: usize = 4096;
        let mut total = 0usize;
        unsafe { size_cb(&mut total as *mut usize, user_ctx) };
        if total > STAGE_CAP {
            return Err(TransportError::BufferTooSmall);
        }
        let mut stage = [0u8; STAGE_CAP];
        let mut written_so_far = 0usize;
        while written_so_far < total {
            let mut chunk_written = 0usize;
            let remaining = total - written_so_far;
            unsafe {
                chunk_cb(
                    stage.as_mut_ptr().add(written_so_far),
                    remaining,
                    &mut chunk_written as *mut usize,
                    user_ctx,
                );
            }
            if chunk_written == 0 {
                return Err(TransportError::BufferTooSmall);
            }
            written_so_far += chunk_written;
        }
        self.publish_raw(&stage[..total])
    }

    fn buffer_error(&self) -> TransportError {
        TransportError::BufferTooSmall
    }

    fn serialization_error(&self) -> TransportError {
        TransportError::SerializationError
    }

    fn unsupported_event_error(&self) -> TransportError {
        TransportError::Unsupported
    }

    unsafe fn register_event_callback(
        &mut self,
        kind: nros_rmw::EventKind,
        deadline_ms: u32,
        cb: nros_rmw::EventCallback,
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), TransportError> {
        let view = NrosRmwPublisher {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        };
        // Cffi event callback ABI matches nros_rmw::EventCallback (layout
        // notes in `rust_adapter`); the generated slot is nullable, so the
        // live fn pointer is wrapped in `Some`.
        let cb: NrosRmwEventCallback = Some(unsafe {
            core::mem::transmute::<
                nros_rmw::EventCallback,
                unsafe extern "C" fn(NrosRmwEventKind, *const NrosRmwEventPayload, *mut c_void),
            >(cb)
        });
        // Issue 0349 — a NULL slot means the backend does not implement this
        // OPTIONAL capability (xrce NULLs all three). Report it as
        // `Unsupported`; never panic, and never make it a registration error.
        //
        // Issue 1164 — NULL is ALSO the deliberate answer of a backend that
        // fills `publisher_take_event` instead, and for those the
        // registration is served here rather than refused. cyclonedds is one:
        // its `drive_io` is a sleep, so it has nowhere safe to call a
        // callback from and hands us its counters to drain.
        let Some(register) = self.vtable.publisher_event_init else {
            return self.register_polled_event(kind, cb, user_ctx);
        };
        let ret = unsafe { register(&view, event_kind_to_c(kind), deadline_ms, cb, user_ctx) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }

    fn supports_event(&self, kind: nros_rmw::EventKind) -> bool {
        // Issue 1164 — SLOT granularity, not per-kind: the C ABI carries no
        // capability query, so the honest answer is "a path exists that could
        // carry this kind for this entity". A backend may still decline the
        // specific kind at registration, which is why `register_event_callback`
        // stays the authority.
        //
        // This used to be the trait default — a flat `false` for every cffi
        // backend, including the ones whose events work. `book/src/concepts/
        // status-events.md` tells applications to gate registration on this
        // call, so a flat `false` made every backend behind this vtable look
        // eventless whether it was or not.
        //
        // Issue 1978 — the ABI now HAS a per-kind query
        // (`event_type_is_supported`); the one helper folds it in.
        pub_event_slot(kind).is_some() && backend_event_type_is_supported(self.vtable, kind)
    }

    fn assert_liveliness(&self) -> Result<(), TransportError> {
        // Phase 108.B — manual liveliness assertion.
        let view_ptr = self as *const _ as *mut Self;
        let view = unsafe { (*view_ptr).make_view() };
        // Issue 0349 — a NULL slot means the backend does not implement this
        // OPTIONAL capability (xrce NULLs all three). Report it as
        // `Unsupported`; never panic, and never make it a registration error.
        //
        // ...but ONLY when the caller actually asked for manual assertion.
        // `rmw_vtable.h` has stated this split since phase 108 — "runtime
        // returns `NROS_RMW_RET_OK` for AUTOMATIC / NONE callers and
        // `NROS_RMW_RET_UNSUPPORTED` for MANUAL_*" — and it was implemented
        // NOWHERE: this comment used to say "the runtime caller (Node) gates
        // the call by liveliness_kind so we just delegate", and
        // `EmbeddedPublisher::assert_liveliness` does no such gating, it
        // forwards. So a publisher with AUTOMATIC liveliness on a backend
        // with a NULL slot read `Unsupported` for a call that had nothing to
        // do. `self.qos` is the REQUEST, which is the right side to ask:
        // `actual_qos` may be the `Unknown` absence on a backend with no
        // read-back, and an absence is not a reason to refuse.
        // (The phase-467 RMW gap-closure design study's Row 7.)
        let Some(assert_liveliness) = self.vtable.publisher_assert_liveliness else {
            return if qos_from_c(&self.qos).liveliness_kind.is_manual() {
                Err(TransportError::Unsupported)
            } else {
                Ok(())
            };
        };
        let ret = unsafe { assert_liveliness(&view) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        // Issue 1164 — asserting liveliness is the other publisher-side data
        // path, and the one after which `LivelinessLost` is most likely to
        // have moved. Same poll point the zenoh shim uses.
        self.poll_status_events();
        Ok(())
    }

    /// The profile the backend GRANTED, read back at create time.
    ///
    /// Answers off the retained value rather than re-entering the backend:
    /// upstream's `rmw_publisher_get_actual_qos` is a property of the entity,
    /// and a backend call here would make an accessor a transport operation on
    /// a `&self` that any callback may hold.
    fn actual_qos(&self) -> QoSProfile {
        qos_from_c(&self.actual_qos)
    }

    /// Upstream `rmw_get_gid_for_publisher`, through the vtable slot.
    ///
    /// The phase-467 RMW gap-closure design study's Q1, step 2. A NULL slot
    /// answers `Unsupported` — uORB and XRCE NULL it. The Rust adapter table
    /// zenoh rides FILLS it now (it was NULL there too until this study, so a
    /// Rust backend with a real identity could not report one). Never an
    /// all-zero gid: that is what the uninitialised `rmw_gid_t` below holds,
    /// so returning it on the NULL path would make "no identity" read exactly
    /// like an answer.
    ///
    /// The backend's `implementation_identifier` is deliberately DROPPED
    /// here. `nros_rmw_cffi_register_named` admits several backends in one
    /// image and gids from two of them are not comparable, so upstream's
    /// pairing matters — but the trait answers bytes, and the identifier a
    /// caller needs is the one on the SESSION it asked. Carrying a second
    /// copy per publisher would be a second place for it to disagree.
    fn get_gid(&self) -> Result<[u8; nros_rmw::PUBLISHER_GID_SIZE], TransportError> {
        let view_ptr = self as *const _ as *mut Self;
        let view = unsafe { (*view_ptr).make_view() };
        let Some(get_gid_for_publisher) = self.vtable.get_gid_for_publisher else {
            return Err(TransportError::Unsupported);
        };
        let mut gid = NrosRmwGid {
            implementation_identifier: core::ptr::null(),
            data: [0u8; nros_rmw::PUBLISHER_GID_SIZE],
        };
        let ret = unsafe { get_gid_for_publisher(&view, &mut gid) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(gid.data)
    }

    /// Upstream `rmw_publisher_count_matched_subscriptions`, through the
    /// vtable slot. Issue 1643 — the slot's first RUNTIME reader (the node
    /// API's `get_subscription_count`); until then only an interop probe and
    /// the backend's own tests asked. A NULL slot answers `Unsupported`.
    fn count_matched_subscriptions(&self) -> Result<usize, TransportError> {
        let Some(count) = self.vtable.publisher_count_matched_subscriptions else {
            return Err(TransportError::Unsupported);
        };
        let view = self.view_shared();
        let mut n: usize = 0;
        // SAFETY: the slot is the backend's, called with a live view of this
        // entity and an out-pointer to a local, per the vtable contract.
        let ret = unsafe { count(&view, &mut n) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(n)
    }
}

impl Drop for CffiPublisher {
    fn drop(&mut self) {
        if !self.backend_data.is_null() {
            let mut view = self.make_view();
            let ret = unsafe {
                (self
                    .vtable
                    .destroy_publisher
                    .expect("rmw vtable: destroy_publisher"))(&mut view)
            };
            // Phase 376 W5 — the slot reports now, and `Drop` is the one caller
            // that cannot propagate. Logging is not a consolation prize: a
            // teardown that failed is a leak, and a leak with no message
            // surfaces later as an allocation failure with no provenance.
            // `nros_log`, never std stdio — issue 0589.
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "destroy_publisher failed with {}; the backend may have leaked the publisher",
                    ret
                );
            }
        }
    }
}

// ============================================================================
// CffiSubscription
// ============================================================================

/// The shim's receiver slot in [`CffiSubscription`]. Pointer-sized whatever
/// the features: the C headers' opaque subscription storage is probed from
/// this struct's size, and a build that unifies `safety-e2e` in must not
/// outgrow the probe that did not (GitHub #7351).
#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
type CompanionSlot = Option<alloc::boxed::Box<nros_rmw::companion::CompanionReceiver>>;
#[cfg(not(all(feature = "alloc", feature = "safety-e2e")))]
type CompanionSlot = Option<core::ptr::NonNull<()>>;

/// Subscription backed by a C vtable.
pub struct CffiSubscription {
    vtable: &'static NrosRmwVtable,
    /// GitHub #7351 -- this layer's companion receiver, for a backend that
    /// refuses companion subscriptions (`NROS_RMW_RET_UNSUPPORTED`): the
    /// backend then takes the companion topic as an ordinary subscription,
    /// and every take here unwraps and verifies each frame with the same
    /// receiver the zenoh backend uses. `None` for every other subscription,
    /// including a companion one the backend verifies itself. Boxed, so a
    /// subscription that is not a companion one pays a pointer.
    #[cfg_attr(not(all(feature = "alloc", feature = "safety-e2e")), allow(dead_code))]
    companion: CompanionSlot,
    topic_name_buf: [u8; NAME_BUF_LEN],
    type_name_buf: [u8; NAME_BUF_LEN],
    qos: NrosRmwQos,
    /// The profile the backend GRANTED, read back at create time.
    ///
    /// Not the request: `qos` above is what was asked for, this is what the
    /// entity runs, and every policy the backend could not report carries its
    /// `*_UNKNOWN` sentinel. `qos_unknown_c()` for a backend with no read-back
    /// slot at all — every policy an absence, which is the honest answer and
    /// is what [`nros_rmw::Publisher::actual_qos`] returns there.
    ///
    /// Read once at create rather than on every call: upstream's
    /// `rmw_*_get_actual_qos` is a property of the entity, and a slot that
    /// re-enters the backend would make an accessor a transport operation.
    actual_qos: NrosRmwQos,
    can_loan_messages: bool,
    backend_data: *mut c_void,
    /// Phase 231 (RFC-0038) — cached `subscription_supports_in_place` capability,
    /// queried once at creation so `supports_process_in_place(&self)` is cheap.
    supports_in_place: bool,
    /// Issue 0971 — a status that happened where it could not be returned.
    ///
    /// `take_sequence` is contractually a COUNT: a partial drain reports
    /// what it got rather than erroring (`rmw_vtable.h`). So when the drain
    /// stops because a message did not fit the caller's slot, there is nowhere
    /// to put `BufferTooSmall` — and this loop used to answer it with `?`,
    /// throwing away the count for the messages it HAD delivered, while the
    /// native Cyclone path answered the same condition with `Ok(count)`.
    ///
    /// The status is parked here and returned by the next call instead. That is
    /// the shape `nros-verification`'s `take_post_fix` already proves for
    /// the single take — check the flag first, clear it, return the error, take
    /// nothing — moved one call later because that is where the contract leaves
    /// room for it.
    pending_status: Option<TransportError>,
    /// Issue 1612 — what the last refused take said the sample needed, as
    /// [`nros_rmw::Subscription::refused_sample_len`] reports it.
    refused_len: Option<usize>,
    /// Issue 1164 — callbacks the runtime serves by polling
    /// `subscription_take_event`, indexed by [`SUB_EVENT_KINDS`]. See the
    /// note above [`PolledEventReg`].
    polled_events: [Cell<Option<PolledEventReg>>; SUB_EVENT_KINDS.len()],
    /// Re-entrancy guard for [`CffiSubscription::poll_status_events`] — a
    /// user callback is free to take, and taking polls. A `Cell`, not a
    /// lock; see the publisher's field of the same name.
    polling_events: Cell<bool>,
    /// Issue 1940 — the waker `register_waker` installed, woken by the
    /// backend through the `subscription_set_on_new_message_callback` slot.
    entity_waker: WakerSlot,
}

impl CffiSubscription {
    /// Issue 1495 — `take_serialized` through the `take_with_info` slot, the
    /// sample's `rmw_message_info_t` converted to a [`MessageInfo`].
    ///
    /// The same pending-status and event-poll rules as `take_serialized`, so
    /// a caller cannot tell the two entry points apart except by the metadata.
    fn take_serialized_via_slot(
        &mut self,
        buf: &mut [u8],
        take_with_info: unsafe extern "C" fn(
            *const generated::rmw_subscription_t,
            *mut generated::rmw_mut_byte_span_t,
            *mut bool,
            *mut generated::rmw_message_info_t,
        ) -> generated::rmw_ret_t,
    ) -> Result<Option<(usize, Option<MessageInfo>)>, TransportError> {
        if let Some(status) = self.pending_status.take() {
            return Err(status);
        }
        self.poll_status_events();
        let view = self.make_view();
        let mut taken = false;
        let mut span = generated::rmw_mut_byte_span_t {
            data: buf.as_mut_ptr(),
            capacity: buf.len(),
            len: 0,
        };
        // SAFETY: an all-zero `rmw_message_info_t` is valid (null identifier,
        // zero gid, false flag); the backend overwrites it on a take.
        let mut raw: generated::rmw_message_info_t = unsafe { core::mem::zeroed() };
        // SAFETY: `view` borrows this subscription's backend handle, `span`
        // points into `buf` with its true capacity, and every out-pointer is
        // a live local for the duration of the call.
        let rc = unsafe { take_with_info(&view, &mut span, &mut taken, &mut raw) };
        if rc != NROS_RMW_RET_OK {
            return Err(error_from_ret(rc));
        }
        if !taken {
            return Ok(None);
        }
        let len = checked_take_len(span.len, buf.len())?;
        Ok(Some((len, Some(message_info_from_raw(&raw)))))
    }
}

/// Issue 1495 — `rmw_message_info_t` → [`MessageInfo`].
///
/// The ABI's "unsupported" sequence sentinel becomes 0, `MessageInfo`'s
/// default — it has no unsupported spelling, and a sentinel cast to `i64` would
/// read as `-1`, a sequence number nobody sent.
pub(crate) fn message_info_from_raw(raw: &generated::rmw_message_info_t) -> MessageInfo {
    const UNSUPPORTED: u64 = u64::MAX;
    let seq = |v: u64| if v == UNSUPPORTED { 0 } else { v as i64 };
    let mut info = MessageInfo::new();
    info.set_source_timestamp(nros_rmw::Time::from_nanos(raw.source_timestamp));
    info.set_received_timestamp(nros_rmw::Time::from_nanos(raw.received_timestamp));
    info.set_publication_sequence_number(seq(raw.publication_sequence_number));
    info.set_reception_sequence_number(seq(raw.reception_sequence_number));
    info.set_publisher_gid(raw.publisher_gid.data);
    info.set_from_intra_process(raw.from_intra_process);
    info
}

/// Issue 2081 — `rmw_service_info_t` → [`ServiceRequestInfo`].
///
/// The ABI spells "not reported" as ZERO (`rmw_service_info_t`'s doc), and the
/// Rust type as `None`: a timestamp of 0 and an all-zero writer GUID become
/// `None`, never `Some(0)`. A request id is reported when its GUID is — the
/// client sequence number alone identifies nothing.
pub(crate) fn service_info_from_raw(raw: &generated::rmw_service_info_t) -> ServiceRequestInfo {
    let ts = |ns: i64| (ns != 0).then(|| nros_rmw::Time::from_nanos(ns));
    let mut writer_guid = [0u8; REQUEST_WRITER_GUID_SIZE];
    for (dst, src) in writer_guid
        .iter_mut()
        .zip(raw.request_id.writer_guid.iter())
    {
        *dst = *src as u8;
    }
    ServiceRequestInfo {
        source_timestamp: ts(raw.source_timestamp),
        received_timestamp: ts(raw.received_timestamp),
        request_id: writer_guid.iter().any(|b| *b != 0).then_some(RequestId {
            writer_guid,
            sequence_number: raw.request_id.sequence_number,
        }),
    }
}

impl CffiSubscription {
    fn make_view(&mut self) -> NrosRmwSubscription {
        NrosRmwSubscription {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        }
    }

    /// `make_view` from a shared borrow — the view is a by-value snapshot the
    /// backend reads and never writes through.
    fn view_shared(&self) -> NrosRmwSubscription {
        NrosRmwSubscription {
            topic_name: self.topic_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            qos: self.qos,
            can_loan_messages: self.can_loan_messages,
            _reserved: [0u8; 7],
            backend_data: self.backend_data,
        }
    }

    /// Issue 1164 — record a callback the runtime will serve by polling
    /// `subscription_take_event`. Returns `Unsupported` when there is no poll
    /// slot either, or when `kind` is not a subscription-side kind.
    fn register_polled_event(
        &self,
        kind: nros_rmw::EventKind,
        cb: NrosRmwEventCallback,
        user_ctx: *mut c_void,
    ) -> Result<(), TransportError> {
        let Some(cb) = cb else {
            return Err(TransportError::Unsupported);
        };
        if self.vtable.subscription_take_event.is_none() {
            return Err(TransportError::Unsupported);
        }
        let Some(slot) = sub_event_slot(kind) else {
            return Err(TransportError::Unsupported);
        };
        self.polled_events[slot].set(Some(PolledEventReg { cb, user_ctx }));
        Ok(())
    }

    /// Issue 1164 — drain `subscription_take_event` for every kind this
    /// subscription has a registered callback for, and fire the callbacks.
    ///
    /// Driven from `has_data` and `take_serialized`, which is literally what
    /// `subscriber.cpp` asks of a caller ("A caller polls them the way it
    /// already polls `has_data`") and the same pair the zenoh shim fires its
    /// own subscription events from. `has_data` is the executor's per-spin
    /// readiness scan, so a subscription owned by the dispatch loop is polled
    /// every spin without the application doing anything.
    ///
    /// The status is copied out of the backend before any callback runs, so
    /// no user code executes while the backend holds a lock of its own.
    fn poll_status_events(&self) {
        let Some(take) = self.vtable.subscription_take_event else {
            return;
        };
        if self.polling_events.replace(true) {
            return;
        }
        for (slot, kind) in SUB_EVENT_KINDS.iter().enumerate() {
            let Some(reg) = self.polled_events[slot].get() else {
                continue;
            };
            let cb = reg.cb;
            let view = self.view_shared();
            let mut payload = empty_event_payload();
            let mut taken = false;
            // SAFETY: `view` is a live snapshot of this subscription;
            // `payload` and `taken` are stack locals the slot writes through,
            // and the slot writes `payload` only when it sets `taken`.
            let rc = unsafe { take(&view, event_kind_to_c(*kind), &mut payload, &mut taken) };
            static SITE: StatusSite = StatusSite::new("subscription_take_event");
            if !status_ok(rc, &SITE) || !taken {
                continue;
            }
            // SAFETY: `cb` and `user_ctx` were supplied together at
            // registration; the registrant keeps `user_ctx` alive for the
            // entity's lifetime. `payload` outlives the call.
            unsafe { cb(event_kind_to_c(*kind), &payload, reg.user_ctx) };
        }
        self.polling_events.set(false);
    }

    /// Phase 231 (RFC-0038) — drive the `process_raw_in_place` vtable slot,
    /// marshalling the Rust `FnOnce` through the C `ctx`/`cb`. A monomorphized
    /// trampoline takes the closure out of a stack `Option` cell and calls it
    /// with the borrowed slice. The named generic `G` is why the public trait
    /// method (which uses APIT) delegates here.
    fn run_process_in_place<G: FnOnce(&[u8])>(&mut self, f: G) -> Result<bool, TransportError> {
        // GitHub #7351 -- a frame this layer verifies is unwrapped into a
        // caller's buffer, never handed out in place (`supports_in_place` is
        // false for one).
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        if self.companion.is_some() {
            let _ = f;
            return Err(TransportError::DeserializationError);
        }
        let Some(slot) = self.vtable.process_raw_in_place else {
            return Err(TransportError::MessageTooLarge);
        };
        unsafe extern "C" fn cb_tramp<G: FnOnce(&[u8])>(
            ctx: *mut c_void,
            message: generated::rmw_byte_span_t,
        ) {
            let cell = unsafe { &mut *(ctx as *mut Option<G>) };
            if let Some(g) = cell.take() {
                g(unsafe { core::slice::from_raw_parts(message.data, message.len) });
            }
        }
        let mut cell: Option<G> = Some(f);
        let mut view = self.make_view();
        // Phase 376 W3.d step A — "processed one" arrives in the out-parameter.
        // The NO_DATA arm is gone: an empty subscription is now OK with
        // `processed = false`, which is what upstream's `taken = false` means.
        let mut processed = false;
        let rc = unsafe {
            slot(
                &mut view,
                &mut cell as *mut Option<G> as *mut c_void,
                Some(cb_tramp::<G>),
                &mut processed,
            )
        };
        if rc != NROS_RMW_RET_OK {
            return Err(error_from_ret(rc));
        }
        Ok(processed)
    }

    pub fn topic_name(&self) -> &str {
        cstr_buf_to_str(&self.topic_name_buf)
    }

    pub fn type_name(&self) -> &str {
        cstr_buf_to_str(&self.type_name_buf)
    }

    pub fn qos(&self) -> NrosRmwQos {
        self.qos
    }

    /// `true` iff the backend exposes the receive loan primitive.
    pub fn can_loan_messages(&self) -> bool {
        self.can_loan_messages
    }
}

/// Read-only view returned by
/// [`CffiSubscription::try_borrow`]. Holds the backend's raw buffer +
/// opaque token until `Drop` fires `sub_release`.
#[cfg(feature = "lending")]
pub struct CffiView<'a> {
    buf: *const u8,
    len: usize,
    token: *mut generated::rmw_loan_token_t,
    subscriber: Option<&'a mut CffiSubscription>,
}

#[cfg(feature = "lending")]
impl<'a> AsRef<[u8]> for CffiView<'a> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `buf` came from `sub_borrow` with length `len`.
        // The borrow contract guarantees the buffer stays valid until
        // `sub_release` fires (in Drop). Lifetime `'a` borrows the
        // subscriber so the slice can't outlive the borrow.
        unsafe { core::slice::from_raw_parts(self.buf, self.len) }
    }
}

#[cfg(feature = "lending")]
impl<'a> Drop for CffiView<'a> {
    fn drop(&mut self) {
        if let Some(sub) = self.subscriber.take()
            && let Some(release) = sub.vtable.return_loaned_message_from_subscription
        {
            let view = sub.make_view();
            // SAFETY: `token` paired with a prior `sub_borrow` on
            // this subscriber and the subscriber is still alive.
            let ret = unsafe { release(&view, self.token) };
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "return_loaned_message_from_subscription failed with {}; the sample may stay checked out",
                    ret
                );
            }
        }
    }
}

#[cfg(feature = "lending")]
impl nros_rmw::SlotBorrowing for CffiSubscription {
    type View<'a> = CffiView<'a>;

    fn try_borrow(&mut self) -> Result<Option<CffiView<'_>>, TransportError> {
        // GitHub #7351 -- a borrowed sample would be the frame, not the
        // message: the caller takes the slow path, which unwraps it.
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        if self.companion.is_some() {
            return Ok(None);
        }
        let Some(borrow) = self.vtable.take_loaned_message else {
            // Phase 124.A — backend doesn't natively borrow; runtime
            // falls back to `take_serialized` into a staging buffer
            // (124.A.3). `None` lets the caller use the slow path.
            return Ok(None);
        };
        let view = self.make_view();
        let mut out_view = generated::rmw_byte_span_t {
            data: core::ptr::null(),
            len: 0,
        };
        let mut out_token: *mut generated::rmw_loan_token_t = core::ptr::null_mut();
        // SAFETY: vtable contract — borrowed pointers stay valid
        // until `sub_release` runs.
        // Phase 376 W3.b/W3.d step A — status returned, `taken` out. The old
        // shape carried the length TWICE (returned and written to `*out_len`)
        // and reconciled them with `min(rc, max(out_len, rc))`, which is `rc`
        // for every input — so a backend whose two answers disagreed had one
        // silently ignored. There is one length now.
        let mut taken = false;
        let rc = unsafe { borrow(&view, &mut out_view, &mut out_token, &mut taken) };
        if rc != NROS_RMW_RET_OK {
            return Err(error_from_ret(rc));
        }
        let (out_buf, len) = (out_view.data, out_view.len);
        if !taken || out_buf.is_null() {
            return Ok(None);
        }
        Ok(Some(CffiView {
            buf: out_buf,
            len,
            token: out_token,
            subscriber: Some(self),
        }))
    }
}

/// A take reported more bytes than the buffer it was handed — issue 0773.
///
/// Every copying take passes the vtable BOTH a pointer and the capacity, so an
/// `out_len` above that capacity is an ABI violation by the backend: it was
/// told how much room there was. The Rust side used to take the number on
/// faith, and a Cyclone service reply of 1005 bytes into a 256-byte buffer
/// panicked the SERVER process with `range end index 1005 out of range for
/// slice of length 256`.
///
/// It fails rather than truncating. `&buf[..cap]` would hand the caller a
/// silently short message — a corrupted payload presented as a good one, which
/// is worse than a loud stop and is the shape issue 0757 spent a phase
/// removing. `BufferTooSmall` is already this crate's word for it (the batch
/// take pre-checks with the same variant), and a caller that wants the sample
/// raises its buffer knob.
fn checked_take_len(out_len: usize, cap: usize) -> Result<usize, TransportError> {
    if out_len > cap {
        return Err(TransportError::BufferTooSmall);
    }
    Ok(out_len)
}

/// Issue 1612 — read the size a refused `take` says its sample needed.
///
/// `NROS_RMW_TAKE_LEN_UNKNOWN` (zero, which the caller pre-sets) is a backend
/// that cannot know, or one written before the rule. A value that would have
/// FIT is not a size anybody needed — a backend that wrote it broke the
/// contract — so it is reported as unknown too, rather than as a number the
/// drop log would print beside a buffer it is smaller than.
fn refused_len_from_span(len: usize, cap: usize) -> Option<usize> {
    (len != generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize && len > cap).then_some(len)
}

impl CffiSubscription {
    /// [`take_serialized`](nros_rmw::Subscription::take_serialized) as the
    /// backend answers it, before any companion frame is unwrapped.
    fn take_serialized_raw(&mut self, buf: &mut [u8]) -> Result<Option<usize>, TransportError> {
        // delivered here too, so a caller that mixes the two entry points still
        // hears about it rather than having it silently outlive the batch that
        // produced it. Cyclone's native flag is checked at both of its take
        // entry points for the same reason.
        if let Some(status) = self.pending_status.take() {
            return Err(status);
        }
        // Issue 1164 — the second poll point, mirroring the zenoh shim, which
        // fires its subscription events from `take_serialized` as well as from
        // `has_data`. A caller that only takes still sees its events.
        self.poll_status_events();
        let mut view = self.make_view();
        // Phase 376 W3.b/W3.d step A — `take` reports through out-parameters.
        // Three arms collapse into one: NO_DATA, a negative error, and the
        // `rc == 0` case that used to mean "zero bytes, treat as nothing" are
        // now `taken = false`, a status check, and `taken = true` with
        // `out_len == 0` respectively. That last one is a real behaviour fix:
        // a legitimately EMPTY message was previously indistinguishable from an
        // empty subscription.
        let mut taken = false;
        // phase-406 W2 — by POINTER: the callee sets `len`, and a by-value copy
        // would discard it. `capacity` in, `len` out.
        //
        // Issue 1612 — `len` starts at `NROS_RMW_TAKE_LEN_UNKNOWN`, and that is
        // load-bearing: it is what lets a backend that never writes `len` on a
        // refusal report "unknown" instead of whatever was on the stack.
        let mut span = generated::rmw_mut_byte_span_t {
            data: buf.as_mut_ptr(),
            capacity: buf.len(),
            len: generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
        };
        let rc = unsafe {
            (self.vtable.take.expect("rmw vtable: take"))(&mut view, &mut span, &mut taken)
        };
        let out_len = span.len;
        if rc != NROS_RMW_RET_OK {
            if rc == NROS_RMW_RET_BUFFER_TOO_SMALL {
                self.refused_len = refused_len_from_span(out_len, buf.len());
            }
            return Err(error_from_ret(rc));
        }
        if !taken {
            return Ok(None);
        }
        // An over-long `out_len` (issue 0773) is refused here, and the number
        // that broke the contract is exactly the size the sample needed.
        checked_take_len(out_len, buf.len())
            .inspect_err(|_| self.refused_len = Some(out_len))
            .map(Some)
    }

    /// [`take_serialized_with_info`](nros_rmw::Subscription::take_serialized_with_info)
    /// as the backend answers it, before any companion frame is unwrapped.
    fn take_serialized_with_info_raw(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, Option<MessageInfo>)>, TransportError> {
        // Issue 1495 — a backend that fills the `take_with_info` slot reports
        // metadata through caller-owned storage, which is the only channel a
        // pure C/C++ backend has: the side table below is written by the Rust
        // adapter alone, so before this dispatch existed Cyclone's
        // `message_info()` callback saw `None` for every sample. A NULL slot
        // keeps the side-table path unchanged (the Rust adapter leaves it
        // NULL and writes the table).
        if let Some(take_with_info) = self.vtable.take_with_info {
            return self.take_serialized_via_slot(buf, take_with_info);
        }
        let key = self.backend_data as usize;
        self.take_serialized_raw(buf)
            .map(|opt| opt.map(|len| (len, take_cffi_message_info(key))))
    }

    /// GitHub #7351 -- take the next companion frame that carries a message,
    /// its payload moved to the front of `buf`. Every frame that is not valid
    /// has been reported by then; a refused one, and a message withheld from a
    /// plain subscription, are skipped.
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    fn take_companion(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, nros_rmw::IntegrityStatus, Option<MessageInfo>)>, TransportError>
    {
        loop {
            match self.take_companion_event(buf)? {
                None => return Ok(None),
                Some((nros_rmw::ValidatedTake::Message { len, status }, info)) => {
                    return Ok(Some((len, status, info)));
                }
                Some((nros_rmw::ValidatedTake::Refused(_), _)) => {}
            }
        }
    }

    /// GitHub #7351 -- take the next companion frame, whether or not it
    /// carries a message, and verify it with the same receiver the zenoh
    /// backend uses: a message is returned with its payload moved to the
    /// front of `buf`, a refused frame as
    /// [`ValidatedTake::Refused`](nros_rmw::ValidatedTake::Refused). A message
    /// withheld from a plain subscription is skipped. `Ok(None)` when nothing
    /// is pending.
    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    fn take_companion_event(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(nros_rmw::ValidatedTake, Option<MessageInfo>)>, TransportError> {
        use nros_rmw::companion::Received;
        loop {
            let Some((len, info)) = self.take_serialized_with_info_raw(buf)? else {
                return Ok(None);
            };
            let Some(receiver) = self.companion.as_mut() else {
                return Err(TransportError::DeserializationError);
            };
            let frame = match nros_rmw::companion::frame_in(&buf[..len]) {
                Ok(r) => r,
                Err(fault) => {
                    receiver.refuse(fault);
                    log_companion_report(receiver, &fault);
                    return Ok(Some((nros_rmw::ValidatedTake::Refused(fault), info)));
                }
            };
            let source = info.as_ref().map(|i| *i.publisher_gid());
            let (off, n, status) = match receiver.receive(&buf[frame], source, wall_clock_ns()) {
                Received::Message(payload, status) => {
                    let off = payload.as_ptr() as usize - buf.as_ptr() as usize;
                    (off, payload.len(), status)
                }
                Received::Withheld(status) => {
                    log_companion_report(receiver, &status);
                    continue;
                }
                Received::Refused(fault) => {
                    log_companion_report(receiver, &fault);
                    return Ok(Some((nros_rmw::ValidatedTake::Refused(fault), info)));
                }
            };
            if !status.is_valid() || status.publisher_changed {
                log_companion_report(receiver, &status);
            }
            buf.copy_within(off..off + n, 0);
            return Ok(Some((
                nros_rmw::ValidatedTake::Message { len: n, status },
                info,
            )));
        }
    }
}

/// GitHub #7351 -- log the report a companion receiver just made, when it is
/// due (the first, then every 64th); the fault hook has already seen it.
#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
fn log_companion_report(
    receiver: &nros_rmw::companion::CompanionReceiver,
    what: &dyn core::fmt::Debug,
) {
    if receiver.log_due() {
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_cffi"),
            "E2E companion frame on '{}' not valid ({:?}); {} reported so far, {} refused",
            receiver.topic(),
            what,
            receiver.reported(),
            receiver.refused()
        );
    }
}

/// The receiver's wall clock for judging a companion frame's age, in ns
/// since the Unix epoch; 0 when the port keeps none (the receiver then
/// judges no age).
#[cfg(all(feature = "alloc", feature = "safety-e2e"))]
fn wall_clock_ns() -> i64 {
    unsafe extern "C" {
        fn nros_platform_time_now_ns() -> u64;
    }
    // SAFETY: a platform-ABI symbol every port defines; no arguments.
    let ns = unsafe { nros_platform_time_now_ns() };
    ns.min(i64::MAX as u64) as i64
}

impl nros_rmw::Subscription for CffiSubscription {
    type Error = TransportError;

    fn supports_process_in_place(&self) -> bool {
        self.supports_in_place
    }

    fn process_raw_in_place(&mut self, f: impl FnOnce(&[u8])) -> Result<bool, Self::Error> {
        self.run_process_in_place(f)
    }

    fn register_waker(&self, waker: &core::task::Waker) -> bool {
        // Issue 1940 — keep the waker here and point the backend at it,
        // through upstream's `set_on_new_message_callback` slot. The
        // slot is re-armed on EVERY call, not only the first: a handle that
        // moved since the last registration (into an arena slot, say) hands
        // the backend its CURRENT address, so a registration can never
        // outlive the place it points at for longer than one re-poll.
        let Some(set_wake) = self.vtable.subscription_set_on_new_message_callback else {
            return false;
        };
        self.entity_waker.register(waker);
        let view_ptr = self as *const _ as *mut Self;
        let mut view = unsafe { (*view_ptr).make_view() };
        let rc = unsafe {
            set_wake(
                &mut view,
                Some(runtime_entity_wake),
                self.entity_waker.as_user_data(),
            )
        };
        rc == NROS_RMW_RET_OK
    }

    fn has_data(&self) -> bool {
        // Issue 1164 — the readiness scan is the poll point `subscriber.cpp`
        // names for `subscription_take_event`. No-op unless something is
        // registered on a backend that fills that slot.
        self.poll_status_events();
        // has_data takes &mut to match the C signature; cast away const
        // because the predicate is logically read-only — backends must
        // not mutate state from has_data.
        let view_ptr = self as *const _ as *mut Self;
        let mut view = unsafe { (*view_ptr).make_view() };
        // Phase 376 W3.d step A — the flag arrives in an out-parameter and the
        // return is a plain status. The old `rc > 0` read a NEGATIVE error as
        // "no data", which is the same answer an empty subscription gives: a
        // broken backend and a quiet one were indistinguishable here. The trait
        // returns `bool` and has no error channel, so an error still maps to
        // false — but now by an explicit decision rather than by the arithmetic
        // happening to say so. Issue 2410: and the first one is REPORTED, since
        // issue 2403's EBADF read as a quiet topic for an entire investigation.
        let mut has = false;
        let rc =
            unsafe { (self.vtable.has_data.expect("rmw vtable: has_data"))(&mut view, &mut has) };
        static SITE: StatusSite = StatusSite::new("subscription has_data");
        status_ok(rc, &SITE) && has
    }

    fn take_serialized(&mut self, buf: &mut [u8]) -> Result<Option<usize>, TransportError> {
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        if self.companion.is_some() {
            return self.take_companion(buf).map(|r| r.map(|(n, _, _)| n));
        }
        self.take_serialized_raw(buf)
    }

    fn refused_sample_len(&self) -> Option<usize> {
        self.refused_len
    }

    fn take_serialized_with_info(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, Option<MessageInfo>)>, TransportError> {
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        if self.companion.is_some() {
            return self
                .take_companion(buf)
                .map(|r| r.map(|(n, _, info)| (n, info)));
        }
        self.take_serialized_with_info_raw(buf)
    }

    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    fn take_validated(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, nros_rmw::IntegrityStatus)>, Self::Error> {
        // GitHub #7383 -- a refused frame is skipped here, as it always was;
        // `take_validated_event` is the take that reports it.
        loop {
            match self.take_validated_event(buf)? {
                None => return Ok(None),
                Some(nros_rmw::ValidatedTake::Message { len, status }) => {
                    return Ok(Some((len, status)));
                }
                Some(nros_rmw::ValidatedTake::Refused(_)) => {}
            }
        }
    }

    #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
    fn take_validated_event(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<nros_rmw::ValidatedTake>, Self::Error> {
        // GitHub #7351 -- a frame this layer verifies is judged here.
        if self.companion.is_some() {
            return self.take_companion_event(buf).map(|r| r.map(|(t, _)| t));
        }
        let key = self.backend_data as usize;
        request_cffi_integrity_status(key);
        let Some(len) = self.take_serialized(buf)? else {
            return Ok(None);
        };
        // A Rust backend answers a refused frame with `taken` and the reason
        // in the side channel; a C backend refuses none.
        if let Some(fault) = take_cffi_refusal(key) {
            return Ok(Some(nros_rmw::ValidatedTake::Refused(fault)));
        }
        let status = take_cffi_integrity_status(key).unwrap_or(nros_rmw::IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: None,
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        });
        Ok(Some(nros_rmw::ValidatedTake::Message { len, status }))
    }

    fn take_sequence(
        &mut self,
        buf: &mut [u8],
        per_msg_cap: usize,
        max_msgs: usize,
        out_lens: &mut [usize],
    ) -> Result<usize, TransportError> {
        // Phase 124.D.2 — runtime fallback. If the backend exposes
        // `take_sequence` natively, call it in one hop; otherwise
        // delegate to the trait's default body which loop-drives
        // `take_serialized`. Either way the caller sees the same shape:
        // contiguous slot block + per-slot length array + count
        // return.
        //
        // GitHub #7351 -- a frame this layer verifies is unwrapped slot by
        // slot, as the zenoh backend does for its own companion
        // subscriptions.
        #[cfg(all(feature = "alloc", feature = "safety-e2e"))]
        if self.companion.is_some() {
            if per_msg_cap == 0 || max_msgs == 0 {
                return Ok(0);
            }
            let limit = max_msgs.min(out_lens.len()).min(buf.len() / per_msg_cap);
            let mut taken = 0;
            while taken < limit {
                let slot = &mut buf[taken * per_msg_cap..(taken + 1) * per_msg_cap];
                match self.take_companion(slot)? {
                    Some((n, _, _)) => {
                        out_lens[taken] = n;
                        taken += 1;
                    }
                    None => break,
                }
            }
            return Ok(taken);
        }
        if let Some(f) = self.vtable.take_sequence {
            if per_msg_cap == 0 || max_msgs == 0 {
                return Ok(0);
            }
            let limit = max_msgs.min(out_lens.len());
            if buf.len() < limit.saturating_mul(per_msg_cap) {
                return Err(TransportError::BufferTooSmall);
            }
            let view = self.make_view();
            // Phase 376 W3.b/W3.d step A — the count arrives in `taken`.
            let mut taken = 0usize;
            let rc = unsafe {
                f(
                    &view,
                    buf.as_mut_ptr(),
                    per_msg_cap,
                    limit,
                    out_lens.as_mut_ptr(),
                    &mut taken,
                )
            };
            if rc != NROS_RMW_RET_OK {
                // Issue 1612 — the batch slot has no span to carry a size, so a
                // refusal here is an UNKNOWN one; an earlier take's number must
                // not be read as this sample's.
                self.refused_len = None;
                return Err(error_from_ret(rc));
            }
            return Ok(taken);
        }
        // Phase 124.D.2 — `take_serialized` loop fallback. Inlined
        // here (rather than dispatching back through the trait
        // default body) so the recursion is structurally
        // impossible — `Subscription::take_sequence` on
        // `CffiSubscription` is THIS function, and forwarding to
        // the default body would deadlock the override.
        if per_msg_cap == 0 || max_msgs == 0 {
            return Ok(0);
        }
        // Issue 0971 — a status parked by an earlier drain is delivered before
        // any new take, and taking nothing this call is the point: the caller
        // has to be able to act on it before it asks for more.
        if let Some(status) = self.pending_status.take() {
            return Err(status);
        }
        let limit = max_msgs.min(out_lens.len());
        if buf.len() < limit.saturating_mul(per_msg_cap) {
            return Err(TransportError::BufferTooSmall);
        }
        let mut count = 0;
        for i in 0..limit {
            let slot = &mut buf[i * per_msg_cap..(i + 1) * per_msg_cap];
            match self.take_serialized(slot) {
                Ok(Some(len)) => {
                    out_lens[i] = len;
                    count += 1;
                }
                Ok(None) => break,
                // Issue 0971 — this arm used to be `?`, which discarded `count`
                // and reported the error, so a caller could not tell how many
                // of the slots it can see are valid. The messages already
                // written are real and are reported; the status is parked for
                // the next call. With nothing delivered yet there is no count
                // worth protecting, so it goes out immediately — which is also
                // what makes the single-message case identical to `take_serialized`.
                Err(e) => {
                    if count == 0 {
                        return Err(e);
                    }
                    self.pending_status = Some(e);
                    break;
                }
            }
        }
        Ok(count)
    }

    fn deserialization_error(&self) -> TransportError {
        TransportError::DeserializationError
    }

    fn unsupported_event_error(&self) -> TransportError {
        TransportError::Unsupported
    }

    unsafe fn register_event_callback(
        &mut self,
        kind: nros_rmw::EventKind,
        deadline_ms: u32,
        cb: nros_rmw::EventCallback,
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), TransportError> {
        let view = self.make_view();
        let cb: NrosRmwEventCallback = Some(unsafe {
            core::mem::transmute::<
                nros_rmw::EventCallback,
                unsafe extern "C" fn(NrosRmwEventKind, *const NrosRmwEventPayload, *mut c_void),
            >(cb)
        });
        // Issue 0349 — a NULL slot means the backend does not implement this
        // OPTIONAL capability (xrce NULLs all three). Report it as
        // `Unsupported`; never panic, and never make it a registration error.
        //
        // Issue 1164 — NULL is ALSO the deliberate answer of a backend that
        // fills `subscription_take_event` instead. cyclonedds is one, and
        // says so where it declines: "So `*_event_init` stays NULL here and
        // these two slots carry the surface." Serve those here instead of
        // refusing them.
        let Some(register) = self.vtable.subscription_event_init else {
            return self.register_polled_event(kind, cb, user_ctx);
        };
        let ret = unsafe { register(&view, event_kind_to_c(kind), deadline_ms, cb, user_ctx) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }

    fn supports_event(&self, kind: nros_rmw::EventKind) -> bool {
        // Issue 1164 — slot granularity; see `CffiPublisher::supports_event`
        // for why that is the honest answer and why a flat `false` was not.
        sub_event_slot(kind).is_some() && backend_event_type_is_supported(self.vtable, kind)
    }

    /// The profile the backend GRANTED. See
    /// [`CffiPublisher::actual_qos`](Publisher::actual_qos).
    fn actual_qos(&self) -> QoSProfile {
        qos_from_c(&self.actual_qos)
    }

    /// Upstream `rmw_subscription_count_matched_publishers`, through the
    /// vtable slot. See [`CffiPublisher::count_matched_subscriptions`]
    /// (`Publisher::count_matched_subscriptions`).
    fn count_matched_publishers(&self) -> Result<usize, TransportError> {
        let Some(count) = self.vtable.subscription_count_matched_publishers else {
            return Err(TransportError::Unsupported);
        };
        let view = self.view_shared();
        let mut n: usize = 0;
        // SAFETY: the slot is the backend's, called with a live view of this
        // entity and an out-pointer to a local, per the vtable contract.
        let ret = unsafe { count(&view, &mut n) };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(n)
    }
}

impl Drop for CffiSubscription {
    fn drop(&mut self) {
        if !self.backend_data.is_null() {
            clear_cffi_message_info(self.backend_data as usize);
            let mut view = self.make_view();
            let ret = unsafe {
                (self
                    .vtable
                    .destroy_subscription
                    .expect("rmw vtable: destroy_subscription"))(&mut view)
            };
            // Phase 376 W5 — the slot reports now, and `Drop` is the one caller
            // that cannot propagate. Logging is not a consolation prize: a
            // teardown that failed is a leak, and a leak with no message
            // surfaces later as an allocation failure with no provenance.
            // `nros_log`, never std stdio — issue 0589.
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "destroy_subscription failed with {}; the backend may have leaked the subscription",
                    ret
                );
            }
        }
    }
}

// ============================================================================
// CffiService
// ============================================================================

/// Service server backed by a C vtable.
pub struct CffiService {
    vtable: &'static NrosRmwVtable,
    service_name_buf: [u8; NAME_BUF_LEN],
    type_name_buf: [u8; NAME_BUF_LEN],
    backend_data: *mut c_void,
    /// The profiles the backend GRANTED for this entity's TWO endpoints.
    ///
    /// `create_*` takes ONE profile and builds a request endpoint and a
    /// response endpoint from it; they negotiate against different peers and
    /// may be granted different things, and neither `rmw_service_t` nor
    /// `rmw_client_t` has a `qos` field, so this is the only place the
    /// per-direction answer exists. `qos_unknown_c()` where the backend has no
    /// read-back slot.
    request_qos: NrosRmwQos,
    /// See [`Self::request_qos`].
    response_qos: NrosRmwQos,
    /// Issue 1632 — what the last refused `take_request` said the request
    /// needed, as [`ServiceTrait::refused_request_len`] reports it.
    refused_len: Option<usize>,
    /// Issue 1940 — see [`CffiSubscription`]'s field of the same name.
    entity_waker: WakerSlot,
    /// Issue 1942 — the metadata of the request the last successful
    /// `take_request` returned, as [`ServiceTrait::request_info`] reports it.
    request_info: ServiceRequestInfo,
}

impl CffiService {
    fn make_view(&mut self) -> NrosRmwService {
        NrosRmwService {
            service_name: self.service_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        }
    }

    pub fn service_name(&self) -> &str {
        cstr_buf_to_str(&self.service_name_buf)
    }

    pub fn type_name(&self) -> &str {
        cstr_buf_to_str(&self.type_name_buf)
    }
}

impl ServiceTrait for CffiService {
    type Error = TransportError;

    fn register_waker(&self, waker: &core::task::Waker) -> bool {
        // Issue 1940 — see `CffiSubscription::register_waker`.
        let Some(set_wake) = self.vtable.service_set_on_new_request_callback else {
            return false;
        };
        self.entity_waker.register(waker);
        let view_ptr = self as *const _ as *mut Self;
        let mut view = unsafe { (*view_ptr).make_view() };
        let rc = unsafe {
            set_wake(
                &mut view,
                Some(runtime_entity_wake),
                self.entity_waker.as_user_data(),
            )
        };
        rc == NROS_RMW_RET_OK
    }

    fn has_request(&self) -> bool {
        let view_ptr = self as *const _ as *mut Self;
        let mut view = unsafe { (*view_ptr).make_view() };
        // Phase 376 W3.d step A — see `has_data` above for why an error maps to
        // false explicitly rather than through `rc > 0`.
        let mut has = false;
        let rc = unsafe {
            (self.vtable.has_request.expect("rmw vtable: has_request"))(&mut view, &mut has)
        };
        static SITE: StatusSite = StatusSite::new("service has_request");
        status_ok(rc, &SITE) && has
    }

    fn take_request<'a>(
        &mut self,
        buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, TransportError> {
        let mut seq: i64 = 0;
        let mut view = self.make_view();
        // Phase 376 W3.b/W3.d step A — status returned, payload length and
        // `taken` in out-parameters. The `rc == 0` arm is gone with the same
        // fix `take` got: a zero-length REQUEST is a legitimate message and
        // used to be indistinguishable from an empty queue.
        // Issue 1632 — `len` starts at `NROS_RMW_TAKE_LEN_UNKNOWN`, so a
        // backend that never writes it on a refusal reports "unknown".
        let mut request_span = generated::rmw_mut_byte_span_t {
            data: buf.as_mut_ptr(),
            capacity: buf.len(),
            len: generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
        };
        let mut taken = false;
        // Issue 2081 — a backend that fills `take_request_with_info` reports
        // the request's metadata in this caller-owned struct; one that does not
        // is taken through `take_request`, and only a Rust backend's side table
        // can then say anything.
        // SAFETY: an all-zero `rmw_service_info_t` is valid and means "nothing
        // reported"; the backend overwrites it on a take.
        let mut raw_info: generated::rmw_service_info_t = unsafe { core::mem::zeroed() };
        let with_info = self.vtable.take_request_with_info;
        let rc = unsafe {
            match with_info {
                Some(take_with_info) => take_with_info(
                    &view,
                    &mut request_span,
                    &mut seq,
                    &mut taken,
                    &mut raw_info,
                ),
                None => (self.vtable.take_request.expect("rmw vtable: take_request"))(
                    &mut view,
                    &mut request_span,
                    &mut seq,
                    &mut taken,
                ),
            }
        };
        if rc != NROS_RMW_RET_OK {
            if rc == NROS_RMW_RET_BUFFER_TOO_SMALL {
                self.refused_len = refused_len_from_span(request_span.len, buf.len());
            }
            return Err(error_from_ret(rc));
        }
        if !taken {
            return Ok(None);
        }
        // Issue 2081 — the slot's struct when the backend fills the slot;
        // otherwise issue 1942's side table, which a Rust backend's adapter
        // writes for exactly this take and a pure C backend never does (so it
        // reads `NOT_REPORTED`).
        self.request_info = if with_info.is_some() {
            service_info_from_raw(&raw_info)
        } else {
            take_cffi_service_info(self.backend_data as usize)
        };
        let out_len = request_span.len;
        let len = checked_take_len(out_len, buf.len())
            .inspect_err(|_| self.refused_len = Some(out_len))?;
        Ok(Some(ServiceRequest {
            data: &buf[..len],
            sequence_number: seq,
        }))
    }

    fn refused_request_len(&self) -> Option<usize> {
        self.refused_len
    }

    fn request_info(&self) -> ServiceRequestInfo {
        self.request_info
    }

    fn send_response(&mut self, sequence_number: i64, data: &[u8]) -> Result<(), TransportError> {
        let mut view = self.make_view();
        let ret = unsafe {
            (self
                .vtable
                .send_response
                .expect("rmw vtable: send_response"))(
                &mut view,
                sequence_number,
                generated::rmw_byte_span_t {
                    data: data.as_ptr(),
                    len: data.len(),
                },
            )
        };
        if ret != NROS_RMW_RET_OK {
            return Err(error_from_ret(ret));
        }
        Ok(())
    }

    /// What the REQUEST endpoint — the subscription this service takes
    /// requests on — was granted.
    fn request_subscription_actual_qos(&self) -> QoSProfile {
        qos_from_c(&self.request_qos)
    }

    /// What the RESPONSE endpoint — the publisher this service answers on —
    /// was granted. Not necessarily the same profile: one request built both
    /// endpoints, and they negotiate against different peers.
    fn response_publisher_actual_qos(&self) -> QoSProfile {
        qos_from_c(&self.response_qos)
    }
}

impl Drop for CffiService {
    fn drop(&mut self) {
        if !self.backend_data.is_null() {
            // Issue 1942 — release the side-table slot the adapter may hold for
            // this service, as `CffiSubscription` does for its key.
            clear_cffi_message_info(self.backend_data as usize);
            let mut view = self.make_view();
            let ret = unsafe {
                (self
                    .vtable
                    .destroy_service
                    .expect("rmw vtable: destroy_service"))(&mut view)
            };
            // Phase 376 W5 — the slot reports now, and `Drop` is the one caller
            // that cannot propagate. Logging is not a consolation prize: a
            // teardown that failed is a leak, and a leak with no message
            // surfaces later as an allocation failure with no provenance.
            // `nros_log`, never std stdio — issue 0589.
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "destroy_service failed with {}; the backend may have leaked the service",
                    ret
                );
            }
        }
    }
}

// ============================================================================
// CffiClient
// ============================================================================

/// Service client backed by a C vtable.
pub struct CffiClient {
    vtable: &'static NrosRmwVtable,
    service_name_buf: [u8; NAME_BUF_LEN],
    type_name_buf: [u8; NAME_BUF_LEN],
    backend_data: *mut c_void,
    /// The profiles the backend GRANTED for this entity's TWO endpoints.
    ///
    /// `create_*` takes ONE profile and builds a request endpoint and a
    /// response endpoint from it; they negotiate against different peers and
    /// may be granted different things, and neither `rmw_service_t` nor
    /// `rmw_client_t` has a `qos` field, so this is the only place the
    /// per-direction answer exists. `qos_unknown_c()` where the backend has no
    /// read-back slot.
    request_qos: NrosRmwQos,
    /// See [`Self::request_qos`].
    response_qos: NrosRmwQos,
    /// Issue 1632 — what the last refused `take_response` said the reply
    /// needed, as [`ClientTrait::refused_response_len`] reports it.
    refused_len: Option<usize>,
    /// Issue 1940 — see [`CffiSubscription`]'s field of the same name.
    entity_waker: WakerSlot,
    /// Issue 2136 — the metadata of the reply the last `take_response_raw`
    /// returned, for [`ClientTrait::response_info`].
    response_info: ServiceRequestInfo,
}

impl CffiClient {
    fn make_view(&mut self) -> NrosRmwClient {
        NrosRmwClient {
            service_name: self.service_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        }
    }

    pub fn service_name(&self) -> &str {
        cstr_buf_to_str(&self.service_name_buf)
    }

    pub fn type_name(&self) -> &str {
        cstr_buf_to_str(&self.type_name_buf)
    }
}

impl ClientTrait for CffiClient {
    type Error = TransportError;

    fn register_waker(&self, waker: &core::task::Waker) -> bool {
        // Issue 1940 — see `CffiSubscription::register_waker`.
        let Some(set_wake) = self.vtable.client_set_on_new_response_callback else {
            return false;
        };
        self.entity_waker.register(waker);
        let view_ptr = self as *const _ as *mut Self;
        let mut view = unsafe { (*view_ptr).make_view() };
        let rc = unsafe {
            set_wake(
                &mut view,
                Some(runtime_entity_wake),
                self.entity_waker.as_user_data(),
            )
        };
        rc == NROS_RMW_RET_OK
    }

    fn send_request_raw(&mut self, request: &[u8]) -> Result<i64, TransportError> {
        // Phase-301 (issue 0240) — `send_request_raw` +
        // `take_response_raw` is the ONE request/reply path (the
        // blocking `call_raw` slot is gone from the vtable). Backends
        // that omit the slot get `Unsupported`; the executor surfaces
        // the error instead of silently degrading.
        let Some(f) = self.vtable.send_request else {
            return Err(TransportError::Unsupported);
        };
        let view = self.make_view();
        // Issue 0778 — the id the backend assigned. Issue 2009 — pre-set to
        // `NROS_RMW_SEQUENCE_ID_UNKNOWN`, the way `take`'s `len` is pre-set to
        // `NROS_RMW_TAKE_LEN_UNKNOWN`: a backend that leaves it untouched now
        // reads as "no id", where it used to read as id 0 — a legal id that
        // the correlation layer would have matched against.
        let mut sequence_id: i64 = generated::NROS_RMW_SEQUENCE_ID_UNKNOWN;
        let rc = unsafe {
            f(
                &view,
                generated::rmw_byte_span_t {
                    data: request.as_ptr(),
                    len: request.len(),
                },
                &mut sequence_id,
            )
        };
        if rc != NROS_RMW_RET_OK {
            return Err(error_from_ret(rc));
        }
        Ok(sequence_id)
    }

    fn take_response_raw(
        &mut self,
        reply_buf: &mut [u8],
    ) -> Result<Option<(usize, i64)>, TransportError> {
        // Non-blocking poll only. NULL slot = backend doesn't implement
        // the service-client path; surface Unsupported.
        let Some(f) = self.vtable.take_response else {
            return Err(TransportError::Unsupported);
        };
        let view = self.make_view();
        // Phase 376 W3.b/W3.d step A — see `take_request`.
        // Issue 1632 — pre-set to UNKNOWN, as in `take_request`.
        let mut reply_span = generated::rmw_mut_byte_span_t {
            data: reply_buf.as_mut_ptr(),
            capacity: reply_buf.len(),
            len: generated::NROS_RMW_TAKE_LEN_UNKNOWN as usize,
        };
        let mut taken = false;
        // Issue 2009 — see `send_request_raw`.
        let mut seq: i64 = generated::NROS_RMW_SEQUENCE_ID_UNKNOWN;
        // Issue 2136 — a backend that fills `take_response_with_info` reports
        // the reply's metadata in this caller-owned struct; one that does not
        // is taken through `take_response` and reports nothing.
        // SAFETY: an all-zero `rmw_service_info_t` is valid and means "nothing
        // reported"; the backend overwrites it on a take.
        let mut raw_info: generated::rmw_service_info_t = unsafe { core::mem::zeroed() };
        let with_info = self.vtable.take_response_with_info;
        let rc = unsafe {
            match with_info {
                Some(take_with_info) => {
                    take_with_info(&view, &mut reply_span, &mut seq, &mut taken, &mut raw_info)
                }
                None => f(&view, &mut reply_span, &mut seq, &mut taken),
            }
        };
        if rc != NROS_RMW_RET_OK {
            if rc == NROS_RMW_RET_BUFFER_TOO_SMALL {
                self.refused_len = refused_len_from_span(reply_span.len, reply_buf.len());
            }
            return Err(error_from_ret(rc));
        }
        if !taken {
            return Ok(None);
        }
        // Issue 2136 — this reply's metadata: the slot's struct when the
        // backend fills the slot, `NOT_REPORTED` when it does not.
        self.response_info = if with_info.is_some() {
            service_info_from_raw(&raw_info)
        } else {
            ServiceRequestInfo::NOT_REPORTED
        };
        let out_len = reply_span.len;
        let len = checked_take_len(out_len, reply_buf.len())
            .inspect_err(|_| self.refused_len = Some(out_len))?;
        Ok(Some((len, seq)))
    }

    fn refused_response_len(&self) -> Option<usize> {
        self.refused_len
    }

    fn response_info(&self) -> ServiceRequestInfo {
        self.response_info
    }

    fn service_is_ready(&self) -> Result<bool, TransportError> {
        let Some(f) = self.vtable.service_server_is_available else {
            return Err(TransportError::Unsupported);
        };
        // SAFETY: `f` accepts a `*mut NrosRmwClient`. We
        // construct a transient view from this client's fields the
        // same way `make_view` does, but on `&self` (no mutation
        // required for a graph probe). The borrowed pointers all
        // alias into `&self`, so the lifetime is bounded by the
        // call.
        let view = NrosRmwClient {
            service_name: self.service_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        };
        // Phase 376 W3.d step A — the slot answers through an out-parameter and
        // returns a plain status, so there is no non-spec value left to be
        // lenient about: the old arm treating "any positive other than 1" as
        // available existed only because a count and a status shared one int.
        let mut available = false;
        let rc = unsafe { f(&view, &mut available) };
        if rc != NROS_RMW_RET_OK {
            return Err(error_from_ret(rc));
        }
        Ok(available)
    }

    /// Issue 1978 — upstream (Jazzy) `rmw_get_gid_for_client`, through the
    /// `get_gid_for_client` slot. The client twin of
    /// [`CffiPublisher::get_gid`](Publisher::get_gid); a NULL slot answers
    /// `Unsupported`, never an all-zero gid.
    fn get_gid(&self) -> Result<[u8; nros_rmw::PUBLISHER_GID_SIZE], TransportError> {
        let Some(f) = self.vtable.get_gid_for_client else {
            return Err(TransportError::Unsupported);
        };
        // Same transient `&self` view as `service_is_ready` above.
        let view = NrosRmwClient {
            service_name: self.service_name_buf.as_ptr().cast(),
            type_name: self.type_name_buf.as_ptr().cast(),
            _reserved: [0u8; 8],
            backend_data: self.backend_data,
        };
        let mut gid = NrosRmwGid {
            implementation_identifier: core::ptr::null(),
            data: [0u8; nros_rmw::PUBLISHER_GID_SIZE],
        };
        let rc = unsafe { f(&view, &mut gid) };
        if rc != NROS_RMW_RET_OK {
            return Err(error_from_ret(rc));
        }
        Ok(gid.data)
    }

    /// What the REQUEST endpoint — the publisher this client sends requests on
    /// — was granted.
    fn request_publisher_actual_qos(&self) -> QoSProfile {
        qos_from_c(&self.request_qos)
    }

    /// What the RESPONSE endpoint — the subscription this client takes replies
    /// on — was granted. See [`Self::request_publisher_actual_qos`].
    fn response_subscription_actual_qos(&self) -> QoSProfile {
        qos_from_c(&self.response_qos)
    }
}

impl Drop for CffiClient {
    fn drop(&mut self) {
        if !self.backend_data.is_null() {
            let mut view = self.make_view();
            let ret = unsafe {
                (self
                    .vtable
                    .destroy_client
                    .expect("rmw vtable: destroy_client"))(&mut view)
            };
            // Phase 376 W5 — the slot reports now, and `Drop` is the one caller
            // that cannot propagate. Logging is not a consolation prize: a
            // teardown that failed is a leak, and a leak with no message
            // surfaces later as an allocation failure with no provenance.
            // `nros_log`, never std stdio — issue 0589.
            if ret != NROS_RMW_RET_OK {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_cffi"),
                    "destroy_client failed with {}; the backend may have leaked the client",
                    ret
                );
            }
        }
    }
}

// ============================================================================
// Factory
// ============================================================================

/// RMW factory for the C function table backend.
#[derive(Default)]
pub struct CffiRmw;

impl nros_rmw::Rmw for CffiRmw {
    type Session = CffiSession;
    type Error = TransportError;

    fn open(self, config: &nros_rmw::RmwConfig) -> Result<CffiSession, TransportError> {
        // issue 0331 — the wire values are specified by
        // `nros_rmw_session_mode_t` in rmw_vtable.h; keep this match aligned
        // with it rather than restating bare literals.
        let mode = match config.mode {
            nros_rmw::SessionMode::Client => {
                generated::nros_rmw_session_mode_t::NROS_RMW_SESSION_MODE_CLIENT as u8
            }
            nros_rmw::SessionMode::Peer => {
                generated::nros_rmw_session_mode_t::NROS_RMW_SESSION_MODE_PEER as u8
            }
        };
        // phase-206 W3 — forward `config.properties` instead of dropping it.
        // This was the outbound half of the same silence the cffi adapter had
        // on the inbound side: the trait handed us properties, and the seam
        // threw them away without a word.
        // Issue 1444 — `config.namespace` used to stop here. `Executor::open`
        // fills `RmwConfig { namespace: config.namespace, .. }`, and this seam
        // read every other field and not that one, so the session's own
        // liveliness token sat at the ROOT on every namespaced image — visible
        // as an EXTRA `ros2 node list` line rather than as a wrong one.
        CffiSession::open_with_properties(
            config.locator,
            mode,
            config.domain_id,
            config.node_name,
            config.namespace,
            config.properties,
        )
        .and_then(refuse_without_readiness)
    }
}

/// A runtime session must state how it becomes
/// ready: `Notify` (the backend calls the executor's wake callback on an
/// arrival) or `Waitable` (a handle the port parks on). A session that states
/// neither could only be drained by blocking inside its own receive, which
/// no deadline and no other session can end, so nano-ros cannot keep its
/// real-time wait promise over it. It is refused at open, by name, instead of
/// parked on blindly.
///
/// Every runtime open goes through [`CffiRmw`] (the executor's, an extra
/// session's, the C/C++ support context's), so this is the one place the
/// rule is asked. [`CffiSession`]'s own constructors stay unchecked: they are
/// the seam a backend's own tests drive directly.
///
/// The check borrows the session and the refusal's log line is out of line,
/// so the open path that passes it carries neither a second by-value copy of
/// the session nor the line's format buffer.
// Issue 3008.
#[inline]
pub fn refuse_without_readiness(session: CffiSession) -> Result<CffiSession, TransportError> {
    if states_no_readiness(&session) {
        log_refused_without_readiness();
        // Dropping the session closes it.
        return Err(TransportError::Unsupported);
    }
    Ok(session)
}

/// RFC-0113 D5 -- the session names neither readiness form.
fn states_no_readiness(session: &CffiSession) -> bool {
    use nros_rmw::Session as _;
    matches!(session.readiness_source(), nros_rmw::ReadinessSource::None)
}

#[cold]
#[inline(never)]
fn log_refused_without_readiness() {
    nros_log::log_error!(
        nros_log::get_logger("nros_rmw_cffi"),
        "the session states no readiness form: its backend neither calls a wake \
         callback on an arrival nor reports a handle to park on, so an executor \
         over it could only block inside its receive. Refused. \
         Give the transport a receive notification (for a custom XRCE transport, \
         `nros_rmw_xrce_set_custom_transport_rx_notify`)."
    );
}

impl CffiRmw {
    /// Open a session against a named backend.
    /// `rmw_name` selects an entry from the registry populated by
    /// `nros_rmw_cffi_register_named`.
    pub fn open_with_rmw(
        rmw_name: &str,
        config: &nros_rmw::RmwConfig,
    ) -> Result<CffiSession, TransportError> {
        let mode = match config.mode {
            nros_rmw::SessionMode::Client => 0u8,
            nros_rmw::SessionMode::Peer => 1u8,
        };
        CffiSession::open_named_with_properties(
            rmw_name,
            config.locator,
            mode,
            config.domain_id,
            config.node_name,
            config.namespace,
            config.properties,
        )
        .and_then(refuse_without_readiness)
    }
}

// ============================================================================
// Phase 102.5 — typed-struct roundtrip test
// ============================================================================
//
// Verifies the visible-struct contract end-to-end:
// 1. Runtime fills `topic_name` / `type_name` / `qos` before
//    `create_publisher`.
// 2. Backend's `create_publisher` writes `backend_data` and
//    `can_loan_messages` into the same struct.
// 3. Rust accessors (`CffiPublisher::topic_name()`, `qos()`,
//    `can_loan_messages()`) read back the values without any
//    vtable callback.

// ============================================================================
// Phase 376 W5 — backend log severity
// ============================================================================

/// Map `nros_log`'s ladder onto upstream's.
///
/// `Trace` has no upstream counterpart and folds into `DEBUG`. Losing a
/// distinction upstream never had is better than inventing a value a ROS-side
/// caller could not produce — the mapping is deliberately lossy in the
/// direction that keeps the wire vocabulary standard.
#[must_use]
pub fn rmw_severity_of(severity: nros_log::Severity) -> generated::rmw_log_severity_t::Type {
    match severity {
        nros_log::Severity::Trace | nros_log::Severity::Debug => {
            generated::rmw_log_severity_t::RMW_LOG_SEVERITY_DEBUG
        }
        nros_log::Severity::Info => generated::rmw_log_severity_t::RMW_LOG_SEVERITY_INFO,
        nros_log::Severity::Warn => generated::rmw_log_severity_t::RMW_LOG_SEVERITY_WARN,
        nros_log::Severity::Error => generated::rmw_log_severity_t::RMW_LOG_SEVERITY_ERROR,
        nros_log::Severity::Fatal => generated::rmw_log_severity_t::RMW_LOG_SEVERITY_FATAL,
    }
}

/// Set the verbosity of every registered BACKEND's own logging.
///
/// This is the backend's logger — Cyclone's `dds_log`, zenoh-pico's — not
/// `nros_log`, which is the runtime's and is set directly through
/// `nros_log::Logger::set_level` with no ABI involved.
///
/// Applies to EVERY registered backend, because an image may link more than one
/// (`nros_rmw_cffi_register_named`) and verbosity is a property of the process
/// rather than of a session. Upstream has no equivalent decision to make: it
/// loads one implementation.
///
/// Returns `Unsupported` when no registered backend implements the slot, the
/// first error any backend reported otherwise, and `Ok` when at least one
/// accepted it.
pub fn set_backend_log_severity(severity: nros_log::Severity) -> Result<(), TransportError> {
    const MAX: usize = 8;
    let mut names: [*const core::ffi::c_char; MAX] = [core::ptr::null(); MAX];
    // SAFETY: `names` is `MAX` entries and the callee writes at most that many.
    let n = unsafe { nros_rmw_cffi_registered_names(names.as_mut_ptr(), MAX) };

    let wire = rmw_severity_of(severity);
    let mut applied = false;
    let mut first_err = None;
    for name in names.iter().take(n.min(MAX)) {
        // SAFETY: the registry hands back NUL-terminated static names.
        let vt = unsafe { nros_rmw_cffi_lookup(*name) };
        if vt.is_null() {
            continue;
        }
        // SAFETY: a non-null lookup yields a vtable valid for the image's life.
        let Some(f) = (unsafe { (*vt).set_log_severity }) else {
            continue;
        };
        // SAFETY: the slot takes a plain enum by value.
        let rc = unsafe { f(wire) };
        if rc == NROS_RMW_RET_OK {
            applied = true;
        } else if first_err.is_none() {
            first_err = Some(error_from_ret(rc));
        }
    }

    match (applied, first_err) {
        (true, _) => Ok(()),
        (false, Some(e)) => Err(e),
        (false, None) => Err(TransportError::Unsupported),
    }
}

// ============================================================================
// Phase 376 W4 — the two PURE functions, defined ONCE
// ============================================================================
//
// Declared in `nros/rmw_entity.h`, which explains at length why they are plain
// exported functions rather than vtable slots. The one-line version: a vtable
// slot is the mechanism for letting backends DIFFER, and these two must not.
// They compute over types the ABI defines, they take no entity, and they are
// wanted at create time before any backend has registered.
//
// Defined here for the same reason `nros_rmw_cffi_register_named` is: it keeps
// `nros-rmw-abi` a header-only INTERFACE target, with no compiled TU and no new
// link edge, and it keeps the implementation in ONE place — which is the whole
// point.

/// Reason strings, one per clash bit. SELECTED, never formatted: upstream's
/// implementations `snprintf` their reason, which would pull the printf engine
/// into images that deliberately excluded it.
const CLASH_REASONS: &[(u32, &str)] = &[
    (
        generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_RELIABILITY,
        "reliability: publisher is best-effort, subscription requires reliable; ",
    ),
    (
        generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_DURABILITY,
        "durability: publisher is volatile, subscription requires transient-local; ",
    ),
    (
        generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_DEADLINE,
        "deadline: publisher's period is longer than the subscription requires; ",
    ),
    (
        generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_LIVELINESS_KIND,
        "liveliness: publisher's kind is weaker than the subscription requires; ",
    ),
    (
        generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_LIVELINESS_LEASE,
        "liveliness lease: publisher's lease is longer than the subscription requires; ",
    ),
];

/// `0` means "unset/no check", and `NROS_RMW_DURATION_INFINITE_MS` means
/// explicit infinity — so neither can be compared as a plain number. Map both to
/// "infinitely lax" for an OFFERED duration and "infinitely tolerant" for a
/// REQUESTED one, which is the same thing: `u64::MAX`.
fn duration_or_infinite(ms: u32) -> u64 {
    if ms == 0 || u64::from(ms) == generated::NROS_RMW_DURATION_INFINITE_MS as u64 {
        u64::MAX
    } else {
        u64::from(ms)
    }
}

/// How strict a liveliness kind is. A publisher must assert at least as
/// strongly as the subscription asks.
fn liveliness_strength(kind: u8) -> u8 {
    match u32::from(kind) {
        generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_MANUAL_BY_TOPIC => 3,
        generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_MANUAL_BY_NODE => 2,
        generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_AUTOMATIC => 1,
        _ => 0,
    }
}

/// The DDS request-offered rules, in one place.
/// Does this profile leave any policy UNDETERMINED?
///
/// Phase 376 W5/B2. `*_UNKNOWN` means "the backend could not read this back",
/// which is an ABSENCE, not a value: comparing it as if it were one produces a
/// confident wrong verdict. Upstream's answer to that is
/// `RMW_QOS_COMPATIBILITY_WARNING` — "these look compatible, but I could not
/// check everything" — which was unreachable here until there was a sentinel
/// that could trigger it.
fn qos_has_unknown(q: &NrosRmwQos) -> bool {
    i32::from(q.reliability) == generated::NROS_RMW_RELIABILITY_UNKNOWN
        || i32::from(q.durability) == generated::NROS_RMW_DURABILITY_UNKNOWN
        || i32::from(q.history) == generated::NROS_RMW_HISTORY_UNKNOWN
        || u32::from(q.liveliness_kind)
            == generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_UNKNOWN
}

fn qos_clash_mask(offered: &NrosRmwQos, requested: &NrosRmwQos) -> u32 {
    let mut mask = 0u32;
    if requested.reliability == generated::NROS_RMW_RELIABILITY_RELIABLE as u8
        && offered.reliability == generated::NROS_RMW_RELIABILITY_BEST_EFFORT as u8
    {
        mask |= generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_RELIABILITY;
    }
    if requested.durability == generated::NROS_RMW_DURABILITY_TRANSIENT_LOCAL as u8
        && offered.durability == generated::NROS_RMW_DURABILITY_VOLATILE as u8
    {
        mask |= generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_DURABILITY;
    }
    // A publisher promising samples no more often than every N ms cannot
    // satisfy a subscription that demands one at least every M ms when N > M.
    if duration_or_infinite(offered.deadline_ms) > duration_or_infinite(requested.deadline_ms) {
        mask |= generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_DEADLINE;
    }
    if liveliness_strength(offered.liveliness_kind) < liveliness_strength(requested.liveliness_kind)
    {
        mask |= generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_LIVELINESS_KIND;
    }
    if duration_or_infinite(offered.liveliness_lease_ms)
        > duration_or_infinite(requested.liveliness_lease_ms)
    {
        mask |= generated::nros_rmw_qos_clash_t::NROS_RMW_QOS_CLASH_LIVELINESS_LEASE;
    }
    mask
}

/// See `nros/rmw_entity.h`.
///
/// # Safety
/// `compatibility` and `clash_mask` must be valid for writes when non-NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_rmw_qos_incompatibility_mask(
    offered: NrosRmwQos,
    requested: NrosRmwQos,
    compatibility: *mut generated::rmw_qos_compatibility_type_t::Type,
    clash_mask: *mut u32,
) -> NrosRmwRet {
    if compatibility.is_null() || clash_mask.is_null() {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    let mask = qos_clash_mask(&offered, &requested);
    let undetermined = qos_has_unknown(&offered) || qos_has_unknown(&requested);
    // SAFETY: both checked non-null above.
    unsafe {
        *clash_mask = mask;
        // A definite clash outranks an unknown: policies we COULD compare are
        // already incompatible, and reporting that as a warning would soften a
        // verdict the caller can act on.
        *compatibility = if mask != 0 {
            generated::rmw_qos_compatibility_type_t::RMW_QOS_COMPATIBILITY_ERROR
        } else if undetermined {
            generated::rmw_qos_compatibility_type_t::RMW_QOS_COMPATIBILITY_WARNING
        } else {
            generated::rmw_qos_compatibility_type_t::RMW_QOS_COMPATIBILITY_OK
        };
    }
    NROS_RMW_RET_OK
}

/// See `nros/rmw_entity.h`.
///
/// # Safety
/// `compatibility` must be valid for writes; `reason` must be valid for
/// `reason_size` bytes when non-NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rmw_qos_profile_check_compatible(
    publisher_profile: NrosRmwQos,
    subscription_profile: NrosRmwQos,
    compatibility: *mut generated::rmw_qos_compatibility_type_t::Type,
    reason: *mut core::ffi::c_char,
    reason_size: usize,
) -> NrosRmwRet {
    let mut mask = 0u32;
    // SAFETY: forwarding the caller's `compatibility` pointer, which the callee
    // null-checks; `mask` is a local.
    let rc = unsafe {
        nros_rmw_qos_incompatibility_mask(
            publisher_profile,
            subscription_profile,
            compatibility,
            &mut mask,
        )
    };
    if rc != NROS_RMW_RET_OK {
        return rc;
    }
    if reason.is_null() || reason_size == 0 {
        // The create-time path: the verdict is the whole answer.
        return NROS_RMW_RET_OK;
    }
    // Bounded copy, always NUL-terminated. Truncation is NOT an error: a
    // `BUFFER_TOO_SMALL` here would cost the caller the verdict, which is the
    // half that matters.
    let mut written = 0usize;
    for (bit, text) in CLASH_REASONS {
        if mask & bit == 0 {
            continue;
        }
        for byte in text.as_bytes() {
            if written + 1 >= reason_size {
                break;
            }
            // SAFETY: `written + 1 < reason_size`, so this and the NUL below are
            // both inside the caller's buffer.
            unsafe { *reason.add(written) = *byte as core::ffi::c_char };
            written += 1;
        }
    }
    // SAFETY: `written < reason_size` by the bound above.
    unsafe { *reason.add(written) = 0 };
    NROS_RMW_RET_OK
}

/// See `nros/rmw_entity.h`.
///
/// # Safety
/// Both gids must be valid for reads and `result` valid for writes when
/// non-NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rmw_compare_gids_equal(
    gid1: *const generated::rmw_gid_t,
    gid2: *const generated::rmw_gid_t,
    result: *mut bool,
) -> NrosRmwRet {
    if gid1.is_null() || gid2.is_null() || result.is_null() {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // SAFETY: all three checked non-null above.
    let (a, b) = unsafe { (&*gid1, &*gid2) };
    // Identity first: gids from two backends are never equal, whatever their
    // bytes say. `register_named` admits several backends in one image, so this
    // is reachable here in a way it is not upstream.
    let same_impl = match (a.implementation_identifier, b.implementation_identifier) {
        (x, y) if x == y => true,
        (x, y) if x.is_null() || y.is_null() => false,
        // SAFETY: both non-null, and a backend's identifier is a static C string.
        (x, y) => unsafe { core::ffi::CStr::from_ptr(x) == core::ffi::CStr::from_ptr(y) },
    };
    // SAFETY: checked non-null above.
    unsafe { *result = same_impl && a.data == b.data };
    NROS_RMW_RET_OK
}

#[cfg(test)]
#[allow(static_mut_refs)]
mod tests {
    use super::*;
    use nros_rmw::{Rmw, RmwConfig, Session, SessionMode, TopicInfo};

    /// Issue 2815 -- one warning per distinct depth downgrade, not one per
    /// endpoint: twelve parameter-service endpoints asking 1000 and granted 4
    /// warn once, and a different pair warns again.
    #[cfg(feature = "alloc")]
    #[test]
    fn a_repeated_depth_downgrade_warns_once() {
        let last = core::sync::atomic::AtomicU32::new(0);
        assert!(first_depth_downgrade_in(&last, 1000, 4));
        for _ in 0..11 {
            assert!(!first_depth_downgrade_in(&last, 1000, 4));
        }
        assert!(
            first_depth_downgrade_in(&last, 10, 4),
            "a new pair is new information"
        );
        assert!(
            first_depth_downgrade_in(&last, 1000, 4),
            "and so is the old one again"
        );
    }

    // Stub backend state. Statically allocated; the vtable's
    // `backend_data` round-trips a `&'static mut StubBackend`.
    static mut STUB_OPEN_CALLED: bool = false;
    static mut STUB_CREATE_PUB_CALLED: bool = false;
    static mut STUB_PUBLISH_CALLED: bool = false;
    static mut STUB_LAST_TOPIC_NAME: [u8; 64] = [0u8; 64];
    static mut STUB_LAST_TYPE_NAME: [u8; 64] = [0u8; 64];
    static mut STUB_LAST_QOS: NrosRmwQos = NrosRmwQos {
        reliability: 0,
        durability: 0,
        history: 0,
        liveliness_kind: 0,
        depth: 0,
        _reserved0: 0,
        deadline_ms: 0,
        lifespan_ms: 0,
        liveliness_lease_ms: 0,
        avoid_ros_namespace_conventions: 0,
        _reserved1: [0; 3],
    };

    /// Read a null-terminated `*const u8` into the supplied byte
    /// buffer. Used by the stub backend to capture the topic / type
    /// names that the runtime hands it.
    unsafe fn copy_cstr(src: *const core::ffi::c_char, dst: &mut [u8]) {
        let src = src.cast::<u8>();
        let mut i = 0;
        while i < dst.len() {
            let b = unsafe { *src.add(i) };
            dst[i] = b;
            if b == 0 {
                break;
            }
            i += 1;
        }
    }

    unsafe extern "C" fn stub_create_session(
        _locator: *const core::ffi::c_char,
        _mode: u8,
        _domain_id: u32,
        _node_name: *const core::ffi::c_char,
        _options: *const NrosRmwSessionOptions,
        out: *mut NrosRmwSession,
    ) -> NrosRmwRet {
        unsafe {
            STUB_OPEN_CALLED = true;
            (*out).backend_data = 0xDEAD_BEEFusize as *mut c_void;
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_destroy_session(_session: *mut NrosRmwSession) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_drive_io(
        _session: *mut NrosRmwSession,
        _timeout_ms: i32,
    ) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_create_publisher(
        _session: *const NrosRmwNode,
        _type_support: *const generated::rmw_message_type_support_t,
        _topic_name: *const core::ffi::c_char,
        _domain_id: u32,
        qos: *const NrosRmwQos,
        _options: *const rmw_publisher_options_t,
        out: *mut NrosRmwPublisher,
    ) -> NrosRmwRet {
        // Capture the typed-struct fields the runtime supplied.
        unsafe {
            STUB_CREATE_PUB_CALLED = true;
            copy_cstr((*out).topic_name, &mut STUB_LAST_TOPIC_NAME);
            copy_cstr((*out).type_name, &mut STUB_LAST_TYPE_NAME);
            STUB_LAST_QOS = *qos;
            (*out).backend_data = 0xCAFEusize as *mut c_void;
            (*out).can_loan_messages = true;
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_destroy_publisher(_publisher: *mut NrosRmwPublisher) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_publish_raw(
        publisher: *const NrosRmwPublisher,
        _payload: generated::rmw_byte_span_t,
    ) -> NrosRmwRet {
        // Verify the runtime is still passing the same backend_data
        // and topic_name on every call.
        unsafe {
            STUB_PUBLISH_CALLED = true;
            assert_eq!((*publisher).backend_data as usize, 0xCAFE);
            let mut buf = [0u8; 64];
            copy_cstr((*publisher).topic_name, &mut buf);
            assert_eq!(&buf[..], &STUB_LAST_TOPIC_NAME);
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_create_subscription(
        _: *const NrosRmwNode,
        _: *const generated::rmw_message_type_support_t,
        _: *const core::ffi::c_char,
        _: u32,
        _: *const NrosRmwQos,
        _: *const rmw_subscription_options_t,
        out: *mut NrosRmwSubscription,
    ) -> NrosRmwRet {
        unsafe {
            (*out).backend_data = core::ptr::dangling_mut::<c_void>();
        }
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_destroy_subscription(_: *mut NrosRmwSubscription) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_take(
        _: *const NrosRmwSubscription,
        _out: *mut generated::rmw_mut_byte_span_t,
        taken: *mut bool,
    ) -> NrosRmwRet {
        // Phase 376 W3.d step A — the stub takes nothing, which is now stated
        // rather than encoded as a zero byte count.
        unsafe { *taken = false };
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_has_data(
        _: *mut NrosRmwSubscription,
        out_has_data: *mut bool,
    ) -> NrosRmwRet {
        // Phase 376 W3.d step A — flag out, status returned.
        unsafe { *out_has_data = false };
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_create_service(
        _: *const NrosRmwNode,
        _: *const generated::rmw_service_type_support_t,
        _: *const core::ffi::c_char,
        _: u32,
        _: *const NrosRmwQos,
        _: *const crate::generated::rmw_service_options_t,
        out: *mut NrosRmwService,
    ) -> NrosRmwRet {
        unsafe {
            (*out).backend_data = core::ptr::dangling_mut::<c_void>();
        }
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_destroy_service(_: *mut NrosRmwService) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_take_request(
        _: *const NrosRmwService,
        _: *mut crate::generated::rmw_mut_byte_span_t,
        _: *mut i64,
        taken: *mut bool,
    ) -> NrosRmwRet {
        // Phase 376 W3.d step A — NO_DATA retires: nothing to take is
        // `taken = false` with OK.
        unsafe { *taken = false };
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_has_request(
        _: *mut NrosRmwService,
        out_has_request: *mut bool,
    ) -> NrosRmwRet {
        // Phase 376 W3.d step A — flag out, status returned.
        unsafe { *out_has_request = false };
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_send_response(
        _: *const NrosRmwService,
        _: i64,
        _: crate::generated::rmw_byte_span_t,
    ) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn stub_create_client(
        _: *const NrosRmwNode,
        _: *const generated::rmw_service_type_support_t,
        _: *const core::ffi::c_char,
        _: u32,
        _: *const NrosRmwQos,
        _: *const crate::generated::rmw_client_options_t,
        out: *mut NrosRmwClient,
    ) -> NrosRmwRet {
        unsafe {
            (*out).backend_data = core::ptr::dangling_mut::<c_void>();
        }
        NROS_RMW_RET_OK
    }
    /// phase-521 W6 (RFC-0113 D5) — `CffiRmw` refuses a session stating no
    /// readiness form, so the stub states `Notify`.
    unsafe extern "C" fn stub_readiness_notify(
        _: *const generated::rmw_session_t,
        out_kind: *mut u8,
        out_handle: *mut i32,
    ) -> NrosRmwRet {
        unsafe {
            *out_kind = generated::NROS_RMW_READINESS_NOTIFY as u8;
            *out_handle = -1;
        }
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_destroy_client(_: *mut NrosRmwClient) -> NrosRmwRet {
        NROS_RMW_RET_OK
    }
    unsafe extern "C" fn stub_register_subscription_event(
        _: *const NrosRmwSubscription,
        _: NrosRmwEventKind,
        _: u32,
        _: NrosRmwEventCallback,
        _: *mut c_void,
    ) -> NrosRmwRet {
        NROS_RMW_RET_UNSUPPORTED
    }
    unsafe extern "C" fn stub_register_publisher_event(
        _: *const NrosRmwPublisher,
        _: NrosRmwEventKind,
        _: u32,
        _: NrosRmwEventCallback,
        _: *mut c_void,
    ) -> NrosRmwRet {
        NROS_RMW_RET_UNSUPPORTED
    }
    unsafe extern "C" fn stub_assert_publisher_liveliness(
        _: *const NrosRmwPublisher,
    ) -> NrosRmwRet {
        NROS_RMW_RET_UNSUPPORTED
    }

    static STUB_VTABLE: NrosRmwVtable = NrosRmwVtable {
        create_session: Some(stub_create_session),
        readiness_source: Some(stub_readiness_notify),
        publish_on_demand: None,
        destroy_session: Some(stub_destroy_session),
        drive_io: Some(stub_drive_io),
        create_publisher: Some(stub_create_publisher),
        destroy_publisher: Some(stub_destroy_publisher),
        publish: Some(stub_publish_raw),
        create_subscription: Some(stub_create_subscription),
        destroy_subscription: Some(stub_destroy_subscription),
        take: Some(stub_take),
        has_data: Some(stub_has_data),
        create_service: Some(stub_create_service),
        destroy_service: Some(stub_destroy_service),
        take_request: Some(stub_take_request),
        has_request: Some(stub_has_request),
        send_response: Some(stub_send_response),
        create_client: Some(stub_create_client),
        destroy_client: Some(stub_destroy_client),
        subscription_event_init: Some(stub_register_subscription_event),
        publisher_event_init: Some(stub_register_publisher_event),
        publisher_assert_liveliness: Some(stub_assert_publisher_liveliness),
        ..EMPTY_VTABLE
    };

    // Phase-301 (issue 0241) — boundary semantics of the QoS lowering.

    #[test]
    fn qos_depth_at_u16_max_lowers() {
        let qos = nros_rmw::QoSProfile::default().keep_last(u16::MAX as u32);
        let lowered = NrosRmwQos::try_from(qos).expect("depth 65535 must lower");
        assert_eq!(lowered.depth, u16::MAX);
    }

    #[test]
    fn qos_depth_past_u16_max_is_create_time_error() {
        let qos = nros_rmw::QoSProfile::default().keep_last(u16::MAX as u32 + 1);
        assert_eq!(
            NrosRmwQos::try_from(qos),
            Err(TransportError::InvalidArgument)
        );
    }

    /// issue 0829 — the POLICY sentinel lowers rather than resolving, and the
    /// hand-mirrored C constant agrees with what the Rust profile lowers to.
    ///
    /// Two things at once, both hand-mirror class (issues 0088/0160/0245):
    /// `NROS_RMW_QOS_PROFILE_SYSTEM_DEFAULT` here is a second copy of the macro
    /// in `nros/rmw_entity.h`, and the lowering is a third statement of the same
    /// mapping. All three must say "every field is zero", because a C backend
    /// resolving the sentinel can only do so if it actually receives one.
    #[test]
    fn system_default_lowers_to_all_sentinel_and_matches_the_c_mirror() {
        let lowered = NrosRmwQos::try_from(nros_rmw::QoSProfile::QOS_PROFILE_SYSTEM_DEFAULT)
            .expect("the sentinel profile must lower");

        assert_eq!(
            lowered.reliability as i32,
            generated::NROS_RMW_RELIABILITY_SYSTEM_DEFAULT
        );
        assert_eq!(
            lowered.durability as i32,
            generated::NROS_RMW_DURABILITY_SYSTEM_DEFAULT
        );
        assert_eq!(
            lowered.history as i32,
            generated::NROS_RMW_HISTORY_SYSTEM_DEFAULT
        );
        assert_eq!(lowered.depth, 0, "depth sentinel must lower as 0");
        assert_eq!(
            lowered.liveliness_kind as u32,
            generated::rmw_liveliness_kind_t::NROS_RMW_LIVELINESS_SYSTEM_DEFAULT
        );

        // The hand-mirrored C constant says the same thing.
        assert_eq!(
            lowered, NROS_RMW_QOS_PROFILE_SYSTEM_DEFAULT,
            "the C mirror drifted from what the Rust profile lowers to"
        );
        // And it is NOT `_DEFAULT` — the aliasing was half the 0829 defect.
        assert_ne!(
            NROS_RMW_QOS_PROFILE_SYSTEM_DEFAULT, NROS_RMW_QOS_PROFILE_DEFAULT,
            "SYSTEM_DEFAULT aliased DEFAULT again — see issue 0829"
        );
    }

    #[test]
    fn qos_infinite_sentinel_passes_through_and_reads_as_unset() {
        use nros_rmw::{DURATION_INFINITE_MS, QoSPolicyMask};
        let qos = nros_rmw::QoSProfile {
            deadline_ms: DURATION_INFINITE_MS,
            lifespan_ms: DURATION_INFINITE_MS,
            liveliness_lease_ms: DURATION_INFINITE_MS,
            ..Default::default()
        };
        // Sentinel behaves like 0 at the check sites: no extra policy demanded.
        let required = qos.required_policies();
        assert!(!required.contains(QoSPolicyMask::DEADLINE));
        assert!(!required.contains(QoSPolicyMask::LIFESPAN));
        assert!(!required.contains(QoSPolicyMask::LIVELINESS_LEASE));
        // And lowers unchanged — the C side sees the explicit spelling.
        let lowered = NrosRmwQos::try_from(qos).expect("sentinel must lower");
        assert_eq!(lowered.deadline_ms, DURATION_INFINITE_MS);
        assert_eq!(lowered.lifespan_ms, DURATION_INFINITE_MS);
        assert_eq!(lowered.liveliness_lease_ms, DURATION_INFINITE_MS);
    }

    #[test]
    fn duration_lowering_boundaries() {
        use core::time::Duration;
        use nros_rmw::{DURATION_INFINITE_MS, duration_to_qos_ms};
        // 0 keeps its unset/no-check meaning.
        assert_eq!(duration_to_qos_ms(Duration::ZERO), Ok(0));
        // Sub-ms CEILs to 1 ms — never floors to "no deadline".
        assert_eq!(duration_to_qos_ms(Duration::from_nanos(1)), Ok(1));
        assert_eq!(duration_to_qos_ms(Duration::from_micros(999)), Ok(1));
        assert_eq!(duration_to_qos_ms(Duration::from_millis(1)), Ok(1));
        assert_eq!(duration_to_qos_ms(Duration::from_micros(1001)), Ok(2));
        // Largest representable finite value — one below the best-available
        // sentinel (issue 1973), which no finite duration may lower onto.
        assert_eq!(
            duration_to_qos_ms(Duration::from_millis(DURATION_INFINITE_MS as u64 - 2)),
            Ok(DURATION_INFINITE_MS - 2)
        );
        assert_eq!(
            duration_to_qos_ms(Duration::from_millis(DURATION_INFINITE_MS as u64 - 1)),
            Err(TransportError::InvalidArgument)
        );
        // At / past the sentinel: create-time error, never a clamp (infinite
        // is spelled via the sentinel or 0, not a huge finite duration).
        assert_eq!(
            duration_to_qos_ms(Duration::from_millis(DURATION_INFINITE_MS as u64)),
            Err(TransportError::InvalidArgument)
        );
        assert_eq!(
            duration_to_qos_ms(Duration::from_secs(u64::MAX / 1_000)),
            Err(TransportError::InvalidArgument)
        );
    }

    /// Issue 1942 — the service half of the side channel round-trips each
    /// field's PRESENCE, not just its value: a field the backend left `None`
    /// reads back `None`, never as the zero it is packed over.
    #[cfg(feature = "alloc")]
    #[test]
    fn service_info_side_channel_keeps_absent_fields_absent() {
        let key = 0x1942_usize;
        let only_id = ServiceRequestInfo {
            request_id: Some(RequestId {
                writer_guid: [9; REQUEST_WRITER_GUID_SIZE],
                sequence_number: -3,
            }),
            ..ServiceRequestInfo::NOT_REPORTED
        };
        store_cffi_service_info(key, only_id);
        assert_eq!(take_cffi_service_info(key), only_id);
        // Consumed: a second read without a store reports nothing.
        assert_eq!(
            take_cffi_service_info(key),
            ServiceRequestInfo::NOT_REPORTED
        );
        clear_cffi_message_info(key);
    }

    /// Issue 1942 — the presence byte lives in padding the slot already had,
    /// so the table (issue 0271's footprint concern) does not grow.
    #[cfg(not(all(feature = "alloc", feature = "safety-e2e")))]
    #[test]
    fn service_presence_does_not_widen_the_message_info_slot() {
        assert_eq!(
            core::mem::size_of::<MessageInfoSlot>(),
            core::mem::size_of::<MessageInfo>() + 2 * core::mem::size_of::<usize>()
        );
    }

    #[test]
    fn service_server_no_data_maps_to_none() {
        use nros_rmw::ServiceTrait as _;

        let mut server = CffiService {
            vtable: &STUB_VTABLE,
            service_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::dangling_mut::<c_void>(),
            request_qos: qos_unknown_c(),
            response_qos: qos_unknown_c(),
            refused_len: None,
            entity_waker: WakerSlot::new(),
            request_info: ServiceRequestInfo::NOT_REPORTED,
        };
        let mut buf = [0u8; 16];

        assert!(server.take_request(&mut buf).unwrap().is_none());
    }

    // Issue 2081 — a C backend that fills `take_request_with_info` is HEARD.

    const INFO_GUID: [i8; 16] = [1, -2, 3, -4, 5, -6, 7, -8, 9, 10, 11, 12, 13, 14, 15, 16];

    unsafe extern "C" fn info_take_request(
        _: *const NrosRmwService,
        _: *mut crate::generated::rmw_mut_byte_span_t,
        _: *mut i64,
        _: *mut bool,
    ) -> NrosRmwRet {
        // Never reached: a backend with the info slot is taken through it.
        NROS_RMW_RET_ERROR
    }

    unsafe extern "C" fn info_take_request_with_info(
        _: *const NrosRmwService,
        request: *mut crate::generated::rmw_mut_byte_span_t,
        seq_out: *mut i64,
        taken: *mut bool,
        info: *mut crate::generated::rmw_service_info_t,
    ) -> NrosRmwRet {
        unsafe {
            (*request).len = 4;
            *(*request).data = 0x00;
            *(*request).data.add(1) = 0x01;
            *seq_out = 7; // the backend's reply token, not the client's sequence
            *taken = true;
            (*info).source_timestamp = 1_700_000_000_000_000_001;
            (*info).received_timestamp = 0; // not stamped
            (*info).request_id.writer_guid = INFO_GUID;
            (*info).request_id.sequence_number = 42;
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn zero_take_request_with_info(
        _: *const NrosRmwService,
        request: *mut crate::generated::rmw_mut_byte_span_t,
        seq_out: *mut i64,
        taken: *mut bool,
        _: *mut crate::generated::rmw_service_info_t,
    ) -> NrosRmwRet {
        unsafe {
            (*request).len = 4;
            *seq_out = 1;
            *taken = true;
        }
        NROS_RMW_RET_OK
    }

    static INFO_VTABLE: NrosRmwVtable = NrosRmwVtable {
        take_request: Some(info_take_request),
        take_request_with_info: Some(info_take_request_with_info),
        ..STUB_VTABLE
    };
    static ZERO_INFO_VTABLE: NrosRmwVtable = NrosRmwVtable {
        take_request_with_info: Some(zero_take_request_with_info),
        ..STUB_VTABLE
    };

    fn info_server(vtable: &'static NrosRmwVtable) -> CffiService {
        CffiService {
            vtable,
            service_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            backend_data: 0x2081_0001usize as *mut c_void,
            request_qos: qos_unknown_c(),
            response_qos: qos_unknown_c(),
            refused_len: None,
            entity_waker: WakerSlot::new(),
            request_info: ServiceRequestInfo::NOT_REPORTED,
        }
    }

    /// Issue 2081 — the slot is dispatched in place of `take_request`, its
    /// struct becomes `request_info()`, and the reply token stays the
    /// backend's (`seq_out`), separate from the client's sequence number.
    #[test]
    fn take_request_with_info_reports_the_requests_identity() {
        use nros_rmw::ServiceTrait as _;
        let mut server = info_server(&INFO_VTABLE);
        let mut buf = [0u8; 16];
        let req = server
            .take_request(&mut buf)
            .expect("the slot answers OK")
            .expect("a request was taken");
        assert_eq!(req.sequence_number, 7, "the reply token is the backend's");
        let info = server.request_info();
        let id = info.request_id.expect("a non-zero GUID is a reported id");
        let mut want = [0u8; REQUEST_WRITER_GUID_SIZE];
        for (d, s) in want.iter_mut().zip(INFO_GUID.iter()) {
            *d = *s as u8;
        }
        assert_eq!(id.writer_guid, want);
        assert_eq!(id.sequence_number, 42, "the CLIENT's sequence number");
        assert_eq!(
            info.source_timestamp,
            Some(nros_rmw::Time::from_nanos(1_700_000_000_000_000_001))
        );
        assert_eq!(
            info.received_timestamp, None,
            "0 is not stamped, never Some(0)"
        );
    }

    /// Issue 2081 — an all-zero struct is "nothing reported", not a zero id.
    #[test]
    fn take_request_with_info_zero_struct_is_not_reported() {
        use nros_rmw::ServiceTrait as _;
        let mut server = info_server(&ZERO_INFO_VTABLE);
        let mut buf = [0u8; 16];
        assert!(server.take_request(&mut buf).unwrap().is_some());
        assert_eq!(server.request_info(), ServiceRequestInfo::NOT_REPORTED);
    }

    // Issue 2136 — a C backend that fills `take_response_with_info` is HEARD
    // on the client side too.

    unsafe extern "C" fn info_take_response(
        _: *const NrosRmwClient,
        _: *mut crate::generated::rmw_mut_byte_span_t,
        _: *mut i64,
        _: *mut bool,
    ) -> NrosRmwRet {
        // Never reached: a backend with the info slot is taken through it.
        NROS_RMW_RET_ERROR
    }

    unsafe extern "C" fn info_take_response_with_info(
        _: *const NrosRmwClient,
        reply: *mut crate::generated::rmw_mut_byte_span_t,
        seq_out: *mut i64,
        taken: *mut bool,
        info: *mut crate::generated::rmw_service_info_t,
    ) -> NrosRmwRet {
        unsafe {
            (*reply).len = 4;
            *seq_out = 42; // the correlation id, as `take_response` reports it
            *taken = true;
            (*info).source_timestamp = 1_700_000_000_000_000_002; // server's send
            (*info).received_timestamp = 1_700_000_000_000_000_003; // our arrival
            (*info).request_id.writer_guid = INFO_GUID;
            (*info).request_id.sequence_number = 42;
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn zero_take_response_with_info(
        _: *const NrosRmwClient,
        reply: *mut crate::generated::rmw_mut_byte_span_t,
        seq_out: *mut i64,
        taken: *mut bool,
        info: *mut crate::generated::rmw_service_info_t,
    ) -> NrosRmwRet {
        unsafe {
            (*reply).len = 4;
            *seq_out = 1;
            *taken = true;
            // A sequence number with no GUID is not a reported request id.
            (*info).request_id.sequence_number = 1;
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn plain_take_response(
        _: *const NrosRmwClient,
        reply: *mut crate::generated::rmw_mut_byte_span_t,
        seq_out: *mut i64,
        taken: *mut bool,
    ) -> NrosRmwRet {
        unsafe {
            (*reply).len = 4;
            *seq_out = 5;
            *taken = true;
        }
        NROS_RMW_RET_OK
    }

    static RESPONSE_INFO_VTABLE: NrosRmwVtable = NrosRmwVtable {
        take_response: Some(info_take_response),
        take_response_with_info: Some(info_take_response_with_info),
        ..STUB_VTABLE
    };
    static ZERO_RESPONSE_INFO_VTABLE: NrosRmwVtable = NrosRmwVtable {
        take_response: Some(info_take_response),
        take_response_with_info: Some(zero_take_response_with_info),
        ..STUB_VTABLE
    };
    static PLAIN_RESPONSE_VTABLE: NrosRmwVtable = NrosRmwVtable {
        take_response: Some(plain_take_response),
        take_response_with_info: None,
        ..STUB_VTABLE
    };

    fn info_client(vtable: &'static NrosRmwVtable) -> CffiClient {
        CffiClient {
            vtable,
            service_name_buf: [0u8; NAME_BUF_LEN],
            type_name_buf: [0u8; NAME_BUF_LEN],
            backend_data: 0x2136_0001usize as *mut c_void,
            request_qos: qos_unknown_c(),
            response_qos: qos_unknown_c(),
            refused_len: None,
            entity_waker: WakerSlot::new(),
            response_info: ServiceRequestInfo::NOT_REPORTED,
        }
    }

    /// Issue 2136 — the slot is dispatched in place of `take_response`, and
    /// its struct becomes `response_info()`.
    #[test]
    fn take_response_with_info_reports_the_replys_metadata() {
        let mut client = info_client(&RESPONSE_INFO_VTABLE);
        let mut buf = [0u8; 16];
        let (len, seq) = client
            .take_response_raw(&mut buf)
            .expect("the slot answers OK")
            .expect("a reply was taken");
        assert_eq!((len, seq), (4, 42));
        let info = client.response_info();
        let id = info.request_id.expect("a non-zero GUID is a reported id");
        let mut want = [0u8; REQUEST_WRITER_GUID_SIZE];
        for (d, s) in want.iter_mut().zip(INFO_GUID.iter()) {
            *d = *s as u8;
        }
        assert_eq!(id.writer_guid, want);
        assert_eq!(id.sequence_number, 42);
        assert_eq!(
            info.source_timestamp,
            Some(nros_rmw::Time::from_nanos(1_700_000_000_000_000_002))
        );
        assert_eq!(
            info.received_timestamp,
            Some(nros_rmw::Time::from_nanos(1_700_000_000_000_000_003))
        );
    }

    /// Issue 2136 — an all-zero struct (a bare sequence number included) is
    /// "nothing reported".
    #[test]
    fn take_response_with_info_zero_struct_is_not_reported() {
        let mut client = info_client(&ZERO_RESPONSE_INFO_VTABLE);
        let mut buf = [0u8; 16];
        assert!(client.take_response_raw(&mut buf).unwrap().is_some());
        assert_eq!(client.response_info(), ServiceRequestInfo::NOT_REPORTED);
    }

    /// Issue 2136 — a backend without the slot reports nothing, and a reply
    /// taken after an informed one does not inherit its metadata.
    #[test]
    fn take_response_without_the_slot_reports_nothing() {
        let mut client = info_client(&PLAIN_RESPONSE_VTABLE);
        client.response_info = ServiceRequestInfo {
            source_timestamp: Some(nros_rmw::Time::from_nanos(9)),
            ..ServiceRequestInfo::NOT_REPORTED
        };
        let mut buf = [0u8; 16];
        assert_eq!(client.take_response_raw(&mut buf).unwrap(), Some((4, 5)));
        assert_eq!(client.response_info(), ServiceRequestInfo::NOT_REPORTED);
    }

    #[test]
    fn typed_struct_roundtrip() {
        // Register the stub vtable under its canonical name.
        let ret = unsafe { nros_rmw_cffi_register_named(c"default".as_ptr(), &STUB_VTABLE) };
        assert_eq!(ret, NROS_RMW_RET_OK);

        // Open a session.
        let cfg = RmwConfig {
            mode: SessionMode::Client,
            locator: "tcp/127.0.0.1:7447",
            domain_id: 0,
            node_name: "test_node",
            namespace: "",
            properties: &[],
        };
        let mut session = Rmw::open(CffiRmw, &cfg).expect("session open");
        assert!(unsafe { STUB_OPEN_CALLED });
        assert_eq!(session.node_name(), "test_node");

        // Create a publisher; verify backend received the typed
        // struct with topic_name + qos populated.
        let topic = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "RIHS01_abc");
        let qos = nros_rmw::QoSProfile::default();
        let publisher = session
            .create_publisher(&topic, qos)
            .expect("publisher create");
        assert!(unsafe { STUB_CREATE_PUB_CALLED });
        let topic_buf = unsafe { &STUB_LAST_TOPIC_NAME };
        assert_eq!(
            core::str::from_utf8(topic_buf)
                .unwrap_or("")
                .trim_end_matches('\0'),
            "/chatter"
        );
        let type_buf = unsafe { &STUB_LAST_TYPE_NAME };
        assert_eq!(
            core::str::from_utf8(type_buf)
                .unwrap_or("")
                .trim_end_matches('\0'),
            "std_msgs/msg/Int32"
        );

        // Rust accessors read back the typed-struct fields.
        assert_eq!(publisher.topic_name(), "/chatter");
        assert_eq!(publisher.type_name(), "std_msgs/msg/Int32");
        // issue 0814 — `can_loan_messages` is DERIVED, so a backend cannot
        // over-claim it. `stub_create_publisher` writes `true` into the view
        // while `STUB_VTABLE` inherits `borrow_loaned_message: None` from
        // `EMPTY_VTABLE`; a backend that cannot be asked for a loan does not
        // advertise loans, whatever it wrote. This assertion read `true`
        // before the fix — it was the over-claim, believed.
        assert!(
            !publisher.can_loan_messages(),
            "the stub declared can_loan_messages=true with a NULL \
             borrow_loaned_message slot; the declaration must not win"
        );

        // Publish — verify backend_data round-trips correctly via
        // the typed view.
        use nros_rmw::Publisher as _;
        publisher.publish_raw(&[1u8, 2, 3]).expect("publish");
        assert!(unsafe { STUB_PUBLISH_CALLED });
    }

    /// Issue 2947 -- an entity that states no namespace (`""`, the session's
    /// own identity) and one the executor announces in `/` are the same node,
    /// so they share ONE node-table slot. Kept apart, a one-node image
    /// (`NROS_RMW_MAX_NODES = 1`) refused the second entity, which is how the
    /// threadx-linux C talker lost its `/rosout` writer.
    #[test]
    fn root_namespace_has_one_spelling_in_the_node_table() {
        const NODE: &str = "root_ns_issue_2947";
        let ret = unsafe { nros_rmw_cffi_register_named(c"default".as_ptr(), &STUB_VTABLE) };
        assert_eq!(ret, NROS_RMW_RET_OK);
        let cfg = RmwConfig {
            mode: SessionMode::Client,
            locator: "tcp/127.0.0.1:7447",
            domain_id: 0,
            node_name: NODE,
            namespace: "",
            properties: &[],
        };
        let mut session = Rmw::open(CffiRmw, &cfg).expect("session open");
        let qos = nros_rmw::QoSProfile::default();

        let mut unstated = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "RIHS01_abc");
        unstated.namespace = "";
        let _a = session
            .create_publisher(&unstated, qos)
            .expect("publisher with no stated namespace");
        let mut announced = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "RIHS01_abc");
        announced.node_name = Some(NODE);
        announced.namespace = "/";
        let _b = session
            .create_publisher(&announced, qos)
            .expect("publisher in `/` for the same node");

        let slots: usize = NODE_TABLE
            .iter()
            .filter(|s| s.session_key.load(Ordering::Acquire) != 0 && slot_str(&s.name) == NODE)
            .inspect(|s| assert_eq!(slot_str(&s.namespace_), "/"))
            .count();
        assert_eq!(slots, 1, "`\"\"` and `/` claimed separate node slots");
    }

    // Issue 0332 — an incomplete vtable must be rejected at registration, not
    // panic mid-spin. (The stub tests above register a COMPLETE vtable, so they
    // are the "complete → accepted" guard: if the required-slot list ever
    // over-rejected, those tests would fail at registration.)
    #[test]
    fn register_rejects_incomplete_vtable() {
        // SAFETY: `NrosRmwVtable` is a plain struct of `Option<extern fn>` +
        // POD fields; an all-zero bit pattern is every slot `None` (null-ptr
        // niche) — a valid, empty vtable.
        let empty: NrosRmwVtable = unsafe { core::mem::zeroed() };
        assert_eq!(first_missing_vtable_slot(&empty), Some("create_session"));

        let rc = unsafe { nros_rmw_cffi_register_named(c"incomplete_0332".as_ptr(), &empty) };
        assert_eq!(rc, NROS_RMW_RET_INVALID_ARGUMENT);
    }

    // Issue 0349 — the other direction. The 0332 list used to include three
    // OPTIONAL capability slots, which refused the xrce backend outright (its
    // vtable NULLs all three deliberately). A backend that can publish,
    // subscribe, serve and call is a working backend.
    //
    // This test is the pair to `register_rejects_incomplete_vtable` above: one
    // asserts the gate still bites, this asserts it does not over-bite. Keep
    // ---- issue 1973: BEST_AVAILABLE resolves HERE, for every C backend ----
    //
    // The captured QoS is what the backend's create slot received. Each slot
    // writes its own static, and each test owns its statics, so the parallel
    // test runner cannot interleave them.

    static mut BA_SUB_QOS: Option<NrosRmwQos> = None;
    static mut BA_PUB_QOS: Option<NrosRmwQos> = None;
    static mut BA_NULL_SUB_QOS: Option<NrosRmwQos> = None;

    unsafe extern "C" fn ba_create_subscription(
        _: *const NrosRmwNode,
        _: *const generated::rmw_message_type_support_t,
        _: *const core::ffi::c_char,
        _: u32,
        qos: *const NrosRmwQos,
        _: *const rmw_subscription_options_t,
        out: *mut NrosRmwSubscription,
    ) -> NrosRmwRet {
        unsafe {
            BA_SUB_QOS = Some(*qos);
            (*out).backend_data = core::ptr::dangling_mut::<c_void>();
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn ba_null_create_subscription(
        _: *const NrosRmwNode,
        _: *const generated::rmw_message_type_support_t,
        _: *const core::ffi::c_char,
        _: u32,
        qos: *const NrosRmwQos,
        _: *const rmw_subscription_options_t,
        out: *mut NrosRmwSubscription,
    ) -> NrosRmwRet {
        unsafe {
            BA_NULL_SUB_QOS = Some(*qos);
            (*out).backend_data = core::ptr::dangling_mut::<c_void>();
        }
        NROS_RMW_RET_OK
    }

    unsafe extern "C" fn ba_create_publisher(
        _: *const NrosRmwNode,
        _: *const generated::rmw_message_type_support_t,
        _: *const core::ffi::c_char,
        _: u32,
        qos: *const NrosRmwQos,
        _: *const rmw_publisher_options_t,
        out: *mut NrosRmwPublisher,
    ) -> NrosRmwRet {
        unsafe {
            BA_PUB_QOS = Some(*qos);
            (*out).backend_data = 0xBEEFusize as *mut c_void;
        }
        NROS_RMW_RET_OK
    }

    /// One discovered endpoint for the stub graph slots.
    fn ba_endpoint(publisher: bool, qos: QoSProfile) -> generated::rmw_topic_endpoint_info_t {
        generated::rmw_topic_endpoint_info_t {
            node_name: c"peer".as_ptr(),
            node_namespace: c"/".as_ptr(),
            topic_type: c"std_msgs/msg/Int32".as_ptr(),
            endpoint_type: if publisher {
                generated::rmw_endpoint_type_t::RMW_ENDPOINT_PUBLISHER
            } else {
                generated::rmw_endpoint_type_t::RMW_ENDPOINT_SUBSCRIPTION
            },
            endpoint_gid: generated::rmw_gid_t {
                implementation_identifier: core::ptr::null(),
                data: [0u8; 24],
            },
            qos_profile: NrosRmwQos::try_from(qos).unwrap(),
        }
    }

    /// Two publishers on the topic: both RELIABLE, only one TRANSIENT_LOCAL,
    /// deadlines 50 ms and 200 ms.
    unsafe extern "C" fn ba_publishers(
        _: *const NrosRmwSession,
        _: *const core::ffi::c_char,
        _: bool,
        visitor: generated::rmw_topic_endpoint_info_visitor_t,
    ) -> NrosRmwRet {
        let visit = visitor.visit.unwrap();
        let mut a = QoSProfile::QOS_PROFILE_DEFAULT.transient_local();
        a.deadline_ms = 50;
        let mut b = QoSProfile::QOS_PROFILE_DEFAULT;
        b.deadline_ms = 200;
        for q in [a, b] {
            let info = ba_endpoint(true, q);
            unsafe { visit(visitor.ctx, &info) };
        }
        NROS_RMW_RET_OK
    }

    /// One subscription on the topic: MANUAL_BY_TOPIC with a 100 ms deadline.
    unsafe extern "C" fn ba_subscriptions(
        _: *const NrosRmwSession,
        _: *const core::ffi::c_char,
        _: bool,
        visitor: generated::rmw_topic_endpoint_info_visitor_t,
    ) -> NrosRmwRet {
        let visit = visitor.visit.unwrap();
        let mut q = QoSProfile::QOS_PROFILE_DEFAULT;
        q.liveliness_kind = QoSLivelinessPolicy::ManualByTopic;
        q.deadline_ms = 100;
        let info = ba_endpoint(false, q);
        unsafe { visit(visitor.ctx, &info) };
        NROS_RMW_RET_OK
    }

    fn ba_session(vtable: &'static NrosRmwVtable, mask: nros_rmw::QoSPolicyMask) -> CffiSession {
        CffiSession {
            vtable,
            node_name_buf: [0u8; NAME_BUF_LEN],
            namespace_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::dangling_mut::<c_void>(),
            domain_id: 0,
            qos_policies: mask,
        }
    }

    // Issue 2956 -- the on-demand request reaches a backend only when it has
    // the slot that publishes such a publisher, and the slot gets the topic
    // handed back; without the slot the publisher is held and published
    // through `publish`.
    mod on_demand {
        use super::*;
        use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

        pub(super) static LAST_ON_DEMAND: AtomicU8 = AtomicU8::new(0xFF);
        pub(super) static PUBLISHES: AtomicU32 = AtomicU32::new(0);
        pub(super) static PUTS: AtomicU32 = AtomicU32::new(0);
        pub(super) static PUT_DOMAIN: AtomicU32 = AtomicU32::new(0);
        pub(super) static PUT_TOPIC_OK: AtomicU8 = AtomicU8::new(0);

        pub(super) unsafe extern "C" fn create_publisher(
            _: *const NrosRmwNode,
            _: *const generated::rmw_message_type_support_t,
            _: *const core::ffi::c_char,
            _: u32,
            _: *const NrosRmwQos,
            options: *const rmw_publisher_options_t,
            out: *mut NrosRmwPublisher,
        ) -> NrosRmwRet {
            let flag = unsafe { options.as_ref() }.map_or(0xFE, |o| o.on_demand);
            LAST_ON_DEMAND.store(flag, Ordering::SeqCst);
            unsafe { (*out).backend_data = core::ptr::dangling_mut::<c_void>() };
            NROS_RMW_RET_OK
        }
        pub(super) unsafe extern "C" fn publish(
            _: *const NrosRmwPublisher,
            _: generated::rmw_byte_span_t,
        ) -> NrosRmwRet {
            PUBLISHES.fetch_add(1, Ordering::SeqCst);
            NROS_RMW_RET_OK
        }
        pub(super) unsafe extern "C" fn put(
            _: *const generated::rmw_session_t,
            _: *const NrosRmwPublisher,
            ts: *const generated::rmw_message_type_support_t,
            topic: *const core::ffi::c_char,
            domain_id: u32,
            payload: generated::rmw_byte_span_t,
        ) -> NrosRmwRet {
            let read = |p: *const core::ffi::c_char| {
                unsafe { core::ffi::CStr::from_ptr(p) }
                    .to_str()
                    .unwrap_or("")
            };
            let ts = unsafe { &*ts };
            let ok = read(topic) == "/n/transition_event"
                && read(ts.type_name) == "lifecycle_msgs/msg/TransitionEvent"
                && read(ts.type_hash) == "RIHS01_te"
                && payload.len == 3;
            PUT_TOPIC_OK.store(ok as u8, Ordering::SeqCst);
            PUT_DOMAIN.store(domain_id, Ordering::SeqCst);
            PUTS.fetch_add(1, Ordering::SeqCst);
            NROS_RMW_RET_OK
        }
    }

    #[test]
    fn an_on_demand_publisher_is_asked_for_only_where_the_slot_exists() {
        use core::sync::atomic::Ordering::SeqCst;
        use on_demand::*;
        static WITH_SLOT: NrosRmwVtable = NrosRmwVtable {
            create_publisher: Some(on_demand::create_publisher),
            publish: Some(on_demand::publish),
            publish_on_demand: Some(on_demand::put),
            ..STUB_VTABLE
        };
        static WITHOUT_SLOT: NrosRmwVtable = NrosRmwVtable {
            create_publisher: Some(on_demand::create_publisher),
            publish: Some(on_demand::publish),
            publish_on_demand: None,
            ..STUB_VTABLE
        };
        let topic = TopicInfo::new(
            "/n/transition_event",
            "lifecycle_msgs/msg/TransitionEvent",
            "RIHS01_te",
        )
        .with_domain(7)
        .with_on_demand(true);

        let mut session = ba_session(&WITH_SLOT, nros_rmw::QoSPolicyMask(u32::MAX));
        let p = session
            .create_publisher(&topic, QoSProfile::default())
            .expect("publisher");
        assert_eq!(LAST_ON_DEMAND.load(SeqCst), 1, "asked for: the slot exists");
        session
            .publish_on_demand(&p, &topic, &[1, 2, 3])
            .expect("put");
        assert_eq!(PUTS.load(SeqCst), 1);
        assert_eq!(PUT_TOPIC_OK.load(SeqCst), 1, "the topic is handed back");
        assert_eq!(PUT_DOMAIN.load(SeqCst), 7);
        assert_eq!(PUBLISHES.load(SeqCst), 0, "not through `publish`");

        let mut session = ba_session(&WITHOUT_SLOT, nros_rmw::QoSPolicyMask(u32::MAX));
        let p = session
            .create_publisher(&topic, QoSProfile::default())
            .expect("publisher");
        assert_eq!(
            LAST_ON_DEMAND.load(SeqCst),
            0,
            "never asked for without the slot"
        );
        session
            .publish_on_demand(&p, &topic, &[1, 2, 3])
            .expect("publish");
        assert_eq!(
            PUBLISHES.load(SeqCst),
            1,
            "a held publisher goes through `publish`"
        );
        assert_eq!(PUTS.load(SeqCst), 1);
    }

    /// issue 1973 — the backend's create slot receives the RESOLVED policy,
    /// folded from what its own graph slot reported: a subscription takes
    /// RELIABLE because every publisher offers it, VOLATILE because one does
    /// not offer TRANSIENT_LOCAL, and the LARGEST peer deadline; a publisher
    /// takes RELIABLE / TRANSIENT_LOCAL unconditionally, MANUAL_BY_TOPIC
    /// because a subscription asks for it, and the SMALLEST peer deadline.
    #[test]
    fn best_available_reaches_the_backend_resolved_against_its_graph() {
        static VT: NrosRmwVtable = NrosRmwVtable {
            create_subscription: Some(ba_create_subscription),
            create_publisher: Some(ba_create_publisher),
            get_publishers_info_by_topic: Some(ba_publishers),
            get_subscriptions_info_by_topic: Some(ba_subscriptions),
            ..STUB_VTABLE
        };
        let mut session = ba_session(&VT, nros_rmw::QoSPolicyMask(u32::MAX));
        let topic = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "");

        let _sub = session
            .create_subscription(&topic, QoSProfile::best_available())
            .expect("subscription");
        let got = qos_from_c(&unsafe { BA_SUB_QOS }.expect("create slot ran"));
        assert_eq!(got.reliability, QoSReliabilityPolicy::Reliable);
        assert_eq!(got.durability, QoSDurabilityPolicy::Volatile);
        assert_eq!(got.liveliness_kind, QoSLivelinessPolicy::Automatic);
        assert_eq!(got.deadline_ms, 200);
        assert_eq!(got.liveliness_lease_ms, 0);
        assert_eq!(got.depth, 10, "depth is stated, never resolved");

        let _pub = session
            .create_publisher(&topic, QoSProfile::best_available())
            .expect("publisher");
        let got = qos_from_c(&unsafe { BA_PUB_QOS }.expect("create slot ran"));
        assert_eq!(got.reliability, QoSReliabilityPolicy::Reliable);
        assert_eq!(got.durability, QoSDurabilityPolicy::TransientLocal);
        assert_eq!(got.liveliness_kind, QoSLivelinessPolicy::ManualByTopic);
        assert_eq!(got.deadline_ms, 100);
    }

    /// issue 1973 — a backend with NO graph slot (XRCE, uORB) has discovered
    /// nothing, and a subscription resolves to upstream's nothing-discovered
    /// answer — BEST_EFFORT / VOLATILE / AUTOMATIC — rather than being handed
    /// the request value. A policy the backend does not honour at all clamps
    /// to the SYSTEM_DEFAULT sentinel the backend then resolves itself.
    #[test]
    fn best_available_without_a_graph_slot_resolves_to_nothing_discovered() {
        static VT: NrosRmwVtable = NrosRmwVtable {
            create_subscription: Some(ba_null_create_subscription),
            ..STUB_VTABLE
        };
        let honoured =
            nros_rmw::QoSPolicyMask::RELIABILITY | nros_rmw::QoSPolicyMask::DURABILITY_VOLATILE;
        let mut session = ba_session(&VT, honoured);
        let topic = TopicInfo::new("/chatter", "std_msgs/msg/Int32", "");
        let _sub = session
            .create_subscription(&topic, QoSProfile::best_available())
            .expect("subscription");
        let got = qos_from_c(&unsafe { BA_NULL_SUB_QOS }.expect("create slot ran"));
        assert_eq!(got.reliability, QoSReliabilityPolicy::BestEffort);
        assert_eq!(got.durability, QoSDurabilityPolicy::Volatile);
        // No liveliness bit honoured: AUTOMATIC steps down to the sentinel.
        assert_eq!(got.liveliness_kind, QoSLivelinessPolicy::None);
        assert_eq!(got.deadline_ms, 0);
        assert_eq!(got.liveliness_lease_ms, 0);
    }

    // both — dropping either turns the gate into a one-way ratchet.
    /// phase-381 W6 — a NULL graph slot must say UNSUPPORTED, not "empty".
    ///
    /// The distinction is the whole of W6. A C vtable is a designated
    /// initializer, so every graph slot a backend does not fill is NULL by
    /// omission (XRCE fills only `get_node_names` and the change edge, issue
    /// 2106). If a NULL slot produced `Ok(())` with no visits, a caller
    /// could not tell "this backend cannot answer" from "the graph is empty",
    /// and would conclude a peer is absent when it simply cannot be seen.
    ///
    /// This also guards the reverse defect, which nearly shipped: `CffiSession`
    /// had NO `get_node_names` at all, so it fell through to the trait default
    /// and returned `Unsupported` even for a backend whose slot WAS wired —
    /// cyclone's, once W5 filled it. The slot would have looked implemented
    /// while being dead code, which is issue 0800's overstatement one layer up.
    #[test]
    fn a_null_graph_slot_reports_unsupported_not_an_empty_graph() {
        use nros_rmw::{Session, TransportError};

        // A vtable with every required slot and NO graph slots — the shape a C
        // backend gets from `.field = ...` designated init.
        let mut session = CffiSession {
            vtable: &STUB_VTABLE,
            node_name_buf: [0u8; NAME_BUF_LEN],
            namespace_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::dangling_mut::<c_void>(),
            domain_id: 0,
            // Not exercised here: the QoS mask decides ADMISSION, which the
            // runtime layer does, and these tests script the vtable directly.
            qos_policies: nros_rmw::QoSPolicyMask::NONE,
        };
        let mut seen = 0usize;
        let mut visit = |_n: &str, _ns: &str, _e: Option<&str>| {
            seen += 1;
            true
        };
        let r = Session::get_node_names(&mut session, &mut visit);
        assert!(
            matches!(r, Err(TransportError::Unsupported)),
            "a NULL slot must report Unsupported, got {r:?}"
        );
        assert_eq!(seen, 0, "nothing may be visited when the slot is absent");
    }

    #[test]
    fn register_accepts_vtable_without_optional_capability_slots() {
        let mut vt = STUB_VTABLE;
        vt.publisher_event_init = None;
        vt.subscription_event_init = None;
        vt.publisher_assert_liveliness = None;

        assert_eq!(
            first_missing_vtable_slot(&vt),
            None,
            "QoS-event and liveliness slots are capabilities, not core transport"
        );

        // Deliberately NOT calling `nros_rmw_cffi_register_named` here. The
        // registry is a process global with no removal, so a successful
        // registration leaks a second backend into every other test in this
        // binary and turns single-backend resolution into `Ambiguous`
        // (`typed_struct_roundtrip` goes red). `first_missing_vtable_slot` is
        // the pure function that decides acceptance, so asserting on it tests
        // the same decision without the shared state. The end-to-end
        // "this really does register now" proof is
        // `nros-rmw-xrce-cffi`'s `register_smoke`, which is exactly the
        // backend this over-strict list was refusing.
    }

    // ------------------------------------------------------------------
    // issue 1327 — the four service/client `*_get_actual_qos` slots.
    //
    // Cyclonedds filled all four and NOTHING dispatched them, so the fix for
    // the bug issue 0823 describes sat unreached in the tree. These tests are
    // about the CONSUMER: that a `create_service` / `create_client` reaches
    // each direction's slot, that it hands the slot `UNKNOWN` rather than the
    // request or a zeroed struct, and — issue 1437 — that it KEEPS the answer,
    // because a read-back that is logged and dropped cannot be asked.
    //
    // The pre-load was the REQUEST until issue 1437, which inverted the slot's
    // own contract: `rmw_vtable.h` says a backend writes `*_UNKNOWN` for a
    // policy it cannot determine, so a field nobody overwrote read back as
    // GRANTED and the one consumer saw agreement exactly where the backend had
    // said nothing.
    //
    // They refuse to pass vacuously the same way 0823's ctest does: the
    // scripted backend writes values the requested profile cannot have, so an
    // implementation that echoes its input and one that zeroes it both fail.
    // ------------------------------------------------------------------

    /// Four counters, indexed [service-request, service-response,
    /// client-request, client-response].
    #[cfg(feature = "alloc")]
    static mut QOS_READBACK_CALLS: [u32; 4] = [0; 4];
    /// What each slot was HANDED — the pre-loaded out-struct.
    #[cfg(feature = "alloc")]
    static mut QOS_READBACK_SAW: [Option<NrosRmwQos>; 4] = [None; 4];

    /// A depth no request in these tests states, so reading it back proves the
    /// value came from the entity.
    #[cfg(feature = "alloc")]
    const GRANTED_DEPTH: u16 = 3;

    #[cfg(feature = "alloc")]
    unsafe fn record_and_grant(idx: usize, qos: *mut NrosRmwQos) -> NrosRmwRet {
        unsafe {
            QOS_READBACK_CALLS[idx] += 1;
            QOS_READBACK_SAW[idx] = Some(*qos);
            // Grant something the caller did not ask for, on the two fields
            // `report_qos_downgrade` reads.
            (*qos).reliability = NROS_RMW_RELIABILITY_BEST_EFFORT as u8;
            (*qos).depth = GRANTED_DEPTH;
        }
        NROS_RMW_RET_OK
    }

    #[cfg(feature = "alloc")]
    unsafe extern "C" fn stub_service_request_qos(
        _: *const NrosRmwService,
        qos: *mut NrosRmwQos,
    ) -> NrosRmwRet {
        unsafe { record_and_grant(0, qos) }
    }
    #[cfg(feature = "alloc")]
    unsafe extern "C" fn stub_service_response_qos(
        _: *const NrosRmwService,
        qos: *mut NrosRmwQos,
    ) -> NrosRmwRet {
        unsafe { record_and_grant(1, qos) }
    }
    #[cfg(feature = "alloc")]
    unsafe extern "C" fn stub_client_request_qos(
        _: *const NrosRmwClient,
        qos: *mut NrosRmwQos,
    ) -> NrosRmwRet {
        unsafe { record_and_grant(2, qos) }
    }
    #[cfg(feature = "alloc")]
    unsafe extern "C" fn stub_client_response_qos(
        _: *const NrosRmwClient,
        qos: *mut NrosRmwQos,
    ) -> NrosRmwRet {
        unsafe { record_and_grant(3, qos) }
    }

    /// The two create slots plus all four read-backs, and nothing else — the
    /// shape a backend gets from designated init. `..EMPTY_VTABLE` keeps this
    /// from costing a line per slot the next time the struct grows.
    #[cfg(feature = "alloc")]
    static READBACK_VTABLE: NrosRmwVtable = NrosRmwVtable {
        destroy_session: Some(stub_destroy_session),
        create_service: Some(stub_create_service),
        destroy_service: Some(stub_destroy_service),
        create_client: Some(stub_create_client),
        destroy_client: Some(stub_destroy_client),
        service_request_subscription_get_actual_qos: Some(stub_service_request_qos),
        service_response_publisher_get_actual_qos: Some(stub_service_response_qos),
        client_request_publisher_get_actual_qos: Some(stub_client_request_qos),
        client_response_subscription_get_actual_qos: Some(stub_client_response_qos),
        ..EMPTY_VTABLE
    };

    #[cfg(feature = "alloc")]
    #[test]
    fn service_and_client_create_read_the_granted_qos_back() {
        use nros_rmw::{ServiceInfo, Session};

        let mut session = CffiSession {
            vtable: &READBACK_VTABLE,
            node_name_buf: [0u8; NAME_BUF_LEN],
            namespace_buf: [0u8; NAME_BUF_LEN],
            backend_data: core::ptr::dangling_mut::<c_void>(),
            domain_id: 0,
            // Not exercised here: the QoS mask decides ADMISSION, which the
            // runtime layer does, and these tests script the vtable directly.
            qos_policies: nros_rmw::QoSPolicyMask::NONE,
        };

        unsafe {
            QOS_READBACK_CALLS = [0; 4];
            QOS_READBACK_SAW = [None; 4];
        }

        // A request the scripted grant differs from on both reported fields.
        let requested = nros_rmw::QoSProfile::default().reliable().keep_last(10);
        let lowered = NrosRmwQos::try_from(requested).expect("profile lowers");
        assert_ne!(lowered.depth, GRANTED_DEPTH, "the test's own premise");

        let info = ServiceInfo::new(
            "/add_two_ints",
            "example_interfaces/srv/AddTwoInts",
            "RIHS01",
        );
        let _srv = Session::create_service(&mut session, &info, requested).expect("service");
        let _cli = Session::create_client(&mut session, &info, requested).expect("client");

        // 1327's acceptance: the four stop being inert.
        assert_eq!(
            unsafe { QOS_READBACK_CALLS },
            [1, 1, 1, 1],
            "every service/client direction's read-back must be dispatched once"
        );

        // …and each was handed UNKNOWN, not the request and not a zeroed
        // struct. Both of the wrong pre-loads are a claim the backend did not
        // make: the request says "granted what you asked" for a policy nobody
        // read, and zero says "granted BEST_EFFORT / KEEP_LAST(0)".
        let unknown = qos_unknown_c();
        for (i, saw) in unsafe { QOS_READBACK_SAW }.iter().enumerate() {
            let saw = saw.expect("slot recorded nothing");
            assert_eq!(
                saw.reliability, unknown.reliability,
                "slot {i} was handed reliability {} rather than UNKNOWN {}",
                saw.reliability, unknown.reliability
            );
            assert_eq!(saw.durability, unknown.durability, "slot {i} durability");
            assert_eq!(saw.history, unknown.history, "slot {i} history");
            assert_ne!(
                saw.reliability, lowered.reliability,
                "slot {i} must not be handed the REQUEST — that is the inverted \
                 contract issue 1437 fixed"
            );
        }

        // issue 1437 — the answer is RETAINED, per direction. This is what an
        // accessor can be built on; before it, every one of these four reads
        // went into a log line and was dropped.
        use nros_rmw::{ClientTrait, ServiceTrait};
        assert_eq!(
            ServiceTrait::request_subscription_actual_qos(&_srv).depth,
            u32::from(GRANTED_DEPTH),
            "the service's request direction must report the GRANT"
        );
        assert_eq!(
            ServiceTrait::response_publisher_actual_qos(&_srv).reliability,
            nros_rmw::QoSReliabilityPolicy::BestEffort,
            "the service's response direction must report the GRANT"
        );
        assert_eq!(
            ClientTrait::request_publisher_actual_qos(&_cli).depth,
            u32::from(GRANTED_DEPTH),
            "the client's request direction must report the GRANT"
        );
        assert_ne!(
            ClientTrait::response_subscription_actual_qos(&_cli).depth,
            requested.depth,
            "reporting the request back is the bug, not the feature"
        );
    }

    /// The helper the six sites share: it returns what the BACKEND answered.
    /// An implementation that echoed its input would return the request, and a
    /// zeroing one would return zeros; only a real read returns the grant.
    #[cfg(feature = "alloc")]
    #[test]
    fn the_read_back_helper_returns_the_grant_not_the_request() {
        unsafe {
            QOS_READBACK_CALLS = [0; 4];
            QOS_READBACK_SAW = [None; 4];
        }
        let requested =
            NrosRmwQos::try_from(nros_rmw::QoSProfile::default().reliable().keep_last(10))
                .expect("profile lowers");
        let entity = NrosRmwClient {
            service_name: core::ptr::null(),
            type_name: core::ptr::null(),
            _reserved: [0u8; 8],
            backend_data: core::ptr::null_mut(),
        };
        // SAFETY: the scripted slot reads and writes only `qos`.
        let granted = unsafe {
            granted_qos_of(
                "client request publisher",
                "/add_two_ints",
                &requested,
                &entity,
                Some(stub_client_request_qos),
            )
        };
        assert_eq!(granted.depth, GRANTED_DEPTH);
        assert_eq!(
            granted.reliability, NROS_RMW_RELIABILITY_BEST_EFFORT as u8,
            "the grant, not the request"
        );
        assert_ne!(granted.depth, requested.depth);
    }

    /// A backend with NO read-back slot answers an ABSENCE, never the request.
    ///
    /// This is the arm that decides what XRCE and zenoh-pico report, and the
    /// one where returning the request would be most tempting and most wrong:
    /// there is no negotiation to read, so "you got what you asked for" is a
    /// claim nobody made.
    #[cfg(feature = "alloc")]
    #[test]
    fn a_null_read_back_slot_answers_unknown_not_the_request() {
        let requested =
            NrosRmwQos::try_from(nros_rmw::QoSProfile::default().reliable().keep_last(10))
                .expect("profile lowers");
        let entity = NrosRmwClient {
            service_name: core::ptr::null(),
            type_name: core::ptr::null(),
            _reserved: [0u8; 8],
            backend_data: core::ptr::null_mut(),
        };
        // SAFETY: the slot is NULL, so nothing dereferences `entity`.
        let granted = unsafe {
            granted_qos_of::<NrosRmwClient>(
                "client request publisher",
                "/add_two_ints",
                &requested,
                &entity,
                None,
            )
        };
        assert_eq!(granted.reliability, qos_unknown_c().reliability);
        assert_ne!(
            granted.reliability, requested.reliability,
            "a missing read-back must not be reported as a grant of the request"
        );
        assert!(
            qos_from_c(&granted).has_unknown(),
            "and it must read back as an absence in the Rust vocabulary too"
        );
    }

    // ------------------------------------------------------------------
    // issue 1329 — the route answers the REGISTERED backend, not a union.
    // ------------------------------------------------------------------

    unsafe extern "C" fn stub_supported_qos_policies(
        _: *const NrosRmwSession,
        out_mask: *mut u32,
    ) -> NrosRmwRet {
        // A mask no union in the tree ever produced, so passing this cannot be
        // an accident of the old constant still being returned.
        unsafe {
            *out_mask = (NROS_RMW_QOS_POLICY_RELIABILITY | NROS_RMW_QOS_POLICY_LIFESPAN) as u32
        };
        NROS_RMW_RET_OK
    }

    /// Only what `open_with_vtable` and `Drop` reach, plus the slot under
    /// test — the shape a C backend gets from designated init.
    static QOS_ROUTE_VTABLE: NrosRmwVtable = NrosRmwVtable {
        create_session: Some(stub_create_session),
        destroy_session: Some(stub_destroy_session),
        supported_qos_policies: Some(stub_supported_qos_policies),
        ..EMPTY_VTABLE
    };

    /// The same, with the slot left NULL.
    static QOS_NO_SLOT_VTABLE: NrosRmwVtable = NrosRmwVtable {
        create_session: Some(stub_create_session),
        destroy_session: Some(stub_destroy_session),
        ..EMPTY_VTABLE
    };

    #[test]
    fn the_route_returns_the_registered_backends_mask() {
        use nros_rmw::{QoSPolicyMask, Session};

        let session =
            CffiSession::open_with_vtable(&QOS_ROUTE_VTABLE, "", 0, 0, "n", "", core::ptr::null())
                .expect("session open");
        assert_eq!(
            Session::supported_qos_policies(&session),
            QoSPolicyMask::RELIABILITY | QoSPolicyMask::LIFESPAN,
            "the route must report what the backend said, not a union over every backend"
        );
    }

    /// A NULL slot is the backend declining to say, and the ABI reads that as
    /// honouring nothing. Asserted rather than assumed, because the two
    /// tempting alternatives — the union, or "skip validation" — are both the
    /// bug, and only a test distinguishes this answer from them.
    #[test]
    fn a_backend_that_fills_no_mask_slot_honours_nothing() {
        use nros_rmw::{QoSPolicyMask, Session};

        let session = CffiSession::open_with_vtable(
            &QOS_NO_SLOT_VTABLE,
            "",
            0,
            0,
            "n",
            "",
            core::ptr::null(),
        )
        .expect("session open");
        assert_eq!(
            Session::supported_qos_policies(&session),
            QoSPolicyMask::NONE,
            "a NULL slot is `has not said`, which is not `honours everything`"
        );
    }

    /// A NULL slot is a declared absence — no read, no report, no error. The
    /// caller turns that `None` into UNKNOWN; see
    /// `a_null_read_back_slot_answers_unknown_not_the_request`.
    #[cfg(feature = "alloc")]
    #[test]
    fn a_null_read_back_slot_reports_nothing() {
        let entity = NrosRmwClient {
            service_name: core::ptr::null(),
            type_name: core::ptr::null(),
            _reserved: [0u8; 8],
            backend_data: core::ptr::null_mut(),
        };
        // SAFETY: no slot is called.
        let granted = unsafe {
            read_granted_qos(
                &entity,
                None::<unsafe extern "C" fn(*const NrosRmwClient, *mut NrosRmwQos) -> NrosRmwRet>,
            )
        };
        assert!(granted.is_none());
    }

    // And a required slot must STILL be refused even when everything else is
    // present — so the fix cannot be mistaken for "the gate was weakened".
    #[test]
    fn register_still_rejects_a_missing_required_slot() {
        let mut vt = STUB_VTABLE;
        vt.publish = None;

        assert_eq!(first_missing_vtable_slot(&vt), Some("publish"));

        let rc = unsafe { nros_rmw_cffi_register_named(c"no_publish_0349".as_ptr(), &vt) };
        assert_eq!(rc, NROS_RMW_RET_INVALID_ARGUMENT);
    }
}
