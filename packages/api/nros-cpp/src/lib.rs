//! nros C++ API — header-only C++14 library + Rust FFI staticlib.
//!
//! This crate provides `extern "C"` functions designed for the nros-cpp
//! C++ headers. Unlike `nros-c` (which erases types into opaque handles),
//! `nros-cpp` preserves type information through the FFI boundary — each
//! message/service/action type gets its own FFI function.
//!
//! # Architecture
//!
//! ```text
//! C++ (nros-cpp headers)  →  extern "C"  →  nros-cpp (Rust)  →  nros-node
//! ```
//!
//! The C++ side provides inline opaque storage for all entity handles
//! (publisher, subscription, service, guard condition, executor, action).
//! No heap allocation required — fully alloc-free.
//!
//! All serialization/deserialization happens on the runtime.
//!
//! Every exported entry point that takes a user-supplied `void*`
//! executor handle validates it with `cpp_ctx_checked` (tag check) instead of
//! blind-casting to `*mut CppContext`. Construction (`nros_cpp_init` /
//! `_open_over_session`) and destruction (`nros_cpp_fini`) sites stamp or tear
//! down the tag and are necessarily unchecked.

#![no_std]
#![allow(non_camel_case_types)]
#![allow(dead_code)]

// The `#[cfg(test)]` arm: `executor_storage_check_tests::backing` allocates a
// u64 buffer sized from `nros_cpp_executor_storage_size()`, which is not known
// at compile time. `test-unit` runs `cargo nextest run --workspace` with NO
// features activated, so without `test` here that module compiles against an
// `alloc` that was configured out — rustc says so in as many words ("found an
// item that was configured out"). Gating the test module on the feature
// instead would hide it in the lane that runs it, which is the vacuous-coverage
// shape CLAUDE.md names.
#[cfg(any(feature = "alloc", test))]
extern crate alloc;

// A lib TEST's root is libstd, and the census tests below use it.
#[cfg(test)]
extern crate std;

// `panic-halt` is `nros-c`'s: this crate's feature forwards to it, and `nros-c`
// references the one `panic_halt` crate, so this staticlib carries its handler
// through that rlib. A second `use` here could not tell when `nros-c` sits
// under a test harness (`nros-c/test-harness`, libstd's handler) and made the
// pair E0152 (phase-359 W10 stage C).

// issue 0619 — a lib TEST is a final artifact, so it must link a platform port
// like any real consumer; without one, `nros_platform_clock_ns` and friends are
// declared and never defined. The `posix-c-port` dev-dependency supplies them,
// but a dev-dep nothing REFERENCES is dropped by rustc before its build script's
// `-l` reaches the link line — the `-L …/nros-platform-cffi-*/out` was already
// on the command and the archive still was not. So the reference has to be
// explicit. Deliberately not a weak/no-op sink: issue 0420 was exactly that, a
// log facade that silently did nothing on threadx/nuttx.
#[cfg(feature = "rmw-cffi")]
use nros_node::executor::ffi::ExecutorFfi as _;
#[cfg(test)]
use nros_platform_cffi as _;

// Opt-in RTOS heap-usage tracking (issue 0006). A single shared `HeapStats`
// counter instruments whichever RTOS global allocator is active (exactly one
// platform feature is on at a time). `STATS` sees the Rust global allocator's
// footprint only — zenoh-pico's direct C-side z_malloc/pvPortMalloc traffic is
// not counted, so it under-reports true heap pressure.
//
// Phase 230 1b.3 / RFC-0034 D7 — the platform ABI exposes the TRUE *unified*
// heap figures (`nros_platform_heap_used_bytes` / `_total_bytes`), where the
// platform owns one kernel heap shared by the C side and the Rust
// `#[global_allocator]`. Design: keep `rclc_heap_used_bytes()` /
// `rclc_heap_peak_bytes()` as the Rust-footprint view (unchanged semantics, so
// callers tracking only the Rust allocator keep their meaning) and add
// `rclc_heap_platform_used_bytes()` + `rclc_heap_total_bytes()` that forward to
// the platform query for the unified figure. Both return `0` on ports that
// don't instrument their heap.
//
// phase-361 W8.c / issue 0594 — this crate defines NONE of it. The four
// `#[no_mangle]` names above are the same symbols `nros-c` exports, and
// `nros-c` is a hard dependency below, so enabling `alloc-stats` on both
// crates produced duplicate definitions of `rclc_heap_used_bytes` and friends.
// That is the single-runtime rule already stated for `#[global_allocator]` /
// `#[panic_handler]` / `critical_section::set_impl!` — exactly ONE of each
// across the crate graph — applied to the heap counter too:
// `nros-cpp/alloc-stats` forwards to `nros-c/alloc-stats`.

// Phase 241.D3-rev (W12) × phase-248 — nros-cpp bundles `nros-c` as a HARD dependency,
// and nros-c (behind the platform vtable) owns the no_std `#[global_allocator]`
// (`platform_alloc`), the `#[panic_handler]`, AND the `critical_section::set_impl!`
// (`platform_critical_section`). The single-runtime umbrella permits exactly ONE of each
// across the whole crate graph, so nros-cpp defines NONE of them here — nros-c's serve
// the entire `libnros_cpp.a` (all route through the same `nros_platform_*` vtable). This
// crate's `platform-*` features forward to `nros-c/platform-*` (which enable nros-c's
// `global-allocator` / `critical-section`) and `panic-halt` → `nros-c/panic-halt`.

use core::ffi::{c_char, c_int, c_void};

// phase-313 — force-link the recording backend under `metadata-mode`. The
// transport backend is the image crate's to bundle (RFC-0071 D9); see
// `metadata_backend`.
#[cfg(feature = "metadata-mode")]
mod metadata_backend;

// Phase 241.D3-rev — pull nros-c's FULL `#[no_mangle]` C surface into libnros_cpp.a.
// nros-cpp bundles nros-c as an rlib and links only libnros_cpp.a, so rustc DCEs any
// C entry point the C++ FFI itself never references (e.g. rcl_clock_init) —
// yet a C++ binary may call it via the C ABI. nros-c's own `#[used]` anchor is DCE'd
// as a dependency; referencing it from THIS staticlib root keeps it + the entry
// points it names.
//
// Issue 2623 — referenced from an exported function, never a `#[used]` static. A
// `#[used]` section is `SHF_GNU_RETAIN`, so it survives the final link's
// `--gc-sections` and keeps the whole API in every image. An exported function keeps
// the anchor in the ARCHIVE (a staticlib root's `#[no_mangle]` items are its exports),
// and an image that never calls it drops it, the anchor and every API function it does
// not call.
static _KEEP_C_SURFACE: &[unsafe extern "C" fn()] = &nros_c::c_surface_anchor::C_SURFACE_ANCHOR;

/// cbindgen:ignore
/// Never called: its only job is to make the archive keep nros-c's C surface (see
/// `_KEEP_C_SURFACE`).
#[doc(hidden)]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_keep_c_surface() -> *const core::ffi::c_void {
    core::ptr::addr_of!(_KEEP_C_SURFACE).cast()
}

// Issue 0436 — same DCE class, for the multi-RMW bridge ABI. `nros-bridge` is an
// rlib dep whose `rclc_init_multi` / `rclc_pubsub_bridge_*` exports nothing in
// this crate calls, so rustc drops them from `libnros_cpp.a` and a C++ binary that
// includes `<rclcpp/bridge.hpp>` fails to link. Reference them from the staticlib
// ROOT to keep them (the FORCE_LINK pattern `metadata_backend` uses too).
// Must be a RUST path into the crate (not an `extern "C"` redeclaration): the
// dependency edge is what pulls the rlib's objects into this staticlib. Declaring
// the symbols `extern "C"` only creates UNDEFINED references — verified: the
// archive then carried `U rclc_init_multi` and nothing to satisfy it.
// Kept the same way as `_KEEP_C_SURFACE` (issue 2623).
#[cfg(feature = "bridge")]
static _KEEP_BRIDGE_SURFACE: &[unsafe extern "C" fn(*mut core::ffi::c_void)] =
    &nros_bridge::cffi_surface_anchor::CFFI_SURFACE_ANCHOR;

/// cbindgen:ignore
/// Never called: makes the archive keep the bridge ABI (see `_KEEP_BRIDGE_SURFACE`).
#[cfg(feature = "bridge")]
#[doc(hidden)]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_keep_bridge_surface() -> *const core::ffi::c_void {
    core::ptr::addr_of!(_KEEP_BRIDGE_SURFACE).cast()
}

// Phase 241 W11 (Option D) — `pub mod cpp_surface_anchor { … CPP_SURFACE_ANCHOR }`,
// generated by build.rs (this crate's own ungated `nros_cpp_*` no_mangle surface).
include!(concat!(env!("OUT_DIR"), "/cpp_surface_anchor.rs"));

// Issue 0360 — archive half of the variant stamp; see nros-c/src/lib.rs.
include!(concat!(env!("OUT_DIR"), "/variant_symbol.rs"));

// The recording backend's anchor under `metadata-mode`, else nothing. The
// transport backend is anchored by the image crate that depends on it
// (RFC-0071 D9), never from here.
#[cfg(feature = "metadata-mode")]
const _BACKEND_ANCHOR: &[unsafe extern "C" fn()] = &[metadata_backend::auto_register];
#[cfg(all(feature = "rmw-cffi", not(feature = "metadata-mode")))]
const _BACKEND_ANCHOR: &[unsafe extern "C" fn()] = &[];

// Issue 2623 -- why the roots reference this from an exported function.
/// Combined force-link anchor for a downstream staticlib root
/// (the per-entry `<entry>_runtime` crate, or the image crate). When nros-cpp is bundled
/// as a dependency rlib, its own anchors are DCE'd before that staticlib is emitted; the
/// root references THIS from an exported function to re-pull the full ABI surface —
/// nros-c's C API + nros-cpp's C++ FFI (+ the recording backend under `metadata-mode`).
/// Never from a `#[used]` static: that would keep the whole surface in every linked
/// image, not just in the archive.
#[cfg(feature = "rmw-cffi")]
pub static FORCE_LINK_ANCHOR: &[&[unsafe extern "C" fn()]] = &[
    &nros_c::c_surface_anchor::C_SURFACE_ANCHOR,
    &cpp_surface_anchor::CPP_SURFACE_ANCHOR,
    _BACKEND_ANCHOR,
];

// GitHub #5980 -- the FFI under `<nros/slot.hpp>`'s owned `nros_slot::Slot`.
mod slot;
pub use slot::*;

// ── Core entity modules (alloc-free — caller provides inline storage) ──
// phase-308 — the three executor-side recording hooks the metadata RMW backend
// cannot observe (node identity, timers, guard conditions). No-ops unless
// `metadata-mode` is on.
#[cfg(feature = "rmw-cffi")]
mod device;
#[cfg(feature = "rmw-cffi")]
mod guard_condition;
#[cfg(feature = "rmw-cffi")]
pub use device::*;
#[cfg(feature = "rmw-cffi")]
mod metadata_hooks;
#[cfg(feature = "rmw-cffi")]
mod publisher;
#[cfg(feature = "rmw-cffi")]
mod publisher_block;
#[cfg(feature = "rmw-cffi")]
mod rosout;
#[cfg(feature = "rmw-cffi")]
mod service;
#[cfg(feature = "rmw-cffi")]
mod subscription;
// Issue 1635 — the `/diagnostics` reporter contract monitors publish through.
#[cfg(feature = "rmw-cffi")]
mod diag;
#[cfg(feature = "rmw-cffi")]
pub(crate) use diag::DiagSink;
#[cfg(feature = "rmw-cffi")]
mod timer;
// Issue 2843 / phase-573 W3 -- the C++ API over a stub backend with the
// executor lock installed: a callback waiting for a service leaves the
// executor to other threads.
#[cfg(all(test, feature = "rmw-cffi", feature = "alloc", unix))]
mod tests_wait_lock;
// #6077 -- a scheduler with more than one level, and a worker level, refuse
// an executor with no lock or a lock without the thread identity.
#[cfg(all(test, feature = "rmw-cffi", feature = "alloc", unix))]
mod tests_level_lock;
// #5771 -- the in-callback refusal on a multi-level image: per thread, under
// the executor lock, with no `in_dispatch` flag on a band pass.
#[cfg(all(test, feature = "rmw-cffi", feature = "alloc", unix))]
mod tests_in_callback_refusal;

// ── Action module (alloc-free — caller provides inline storage) ──
#[cfg(feature = "rmw-cffi")]
mod action;
// issue 1496 — which `nros_cpp_*_destroy` releases something and which is a
// no-op over an arena entry, asserted against `needs_drop`. Read by
// `check-cpp-destroy-shape`, which holds every destroy function to a row.
#[cfg(feature = "rmw-cffi")]
mod destroy_shape;

// Phase 115.D — runtime-pluggable custom transport. Always-on (no
// rmw-* gate) because the registration is platform-side, not RMW-side.
mod transport;

// Phase 269 (W0) — executor-shim: lifecycle + parameter FFI over the CppContext handle.
mod lifecycle_shim;
mod params_shim;

// Issue 0790 — ordered shutdown hooks over the CppContext handle. Not
// `rmw-cffi`-gated at the module level: the typedefs and the invalid-handle
// constant are part of the header whether or not a backend is linked, and the
// four entry points carry the gate individually (they need `ctx.executor`).
mod shutdown;

// Issue 2154 — the tick-time client dispatch FFI
// (~~`nros_cpp_tick_ctx_call_raw`~~ / ~~`nros_cpp_tick_ctx_send_goal_raw`~~,
// Phase 212.M-F.4.c) is withdrawn. A C++ component has no `tick` hook, so
// nothing could hand it a real tick context, and both symbols returned
// `NROS_CPP_RET_ERROR` for every well-formed call. A C++ component calls
// services and sends goals through its own client handles.

// ============================================================================
// Error codes (mirror nros-c for consistency)
// ============================================================================

/// Return type for nros C++ FFI functions.
pub type nros_cpp_ret_t = c_int;

// Issue 0229 — ONE return-code numbering across all three spaces: these
// constants are value-identical to nros-c's `RCLC_RET_*` (and to C++
// `rclcpp::ErrorCode`); `Result(any C code)` is correct by identity. The
// static_assert pin tables in nros-cpp's result.hpp / parameter.hpp fail
// the build on any re-divergence. (Pre-#229 this space numbered -4..-8
// differently from rcl_ret_t — a raw -5 read as "Full" when the C side
// meant ALREADY_EXISTS.)
/// Success.
pub const NROS_CPP_RET_OK: nros_cpp_ret_t = 0;
/// Generic error.
pub const NROS_CPP_RET_ERROR: nros_cpp_ret_t = -1;
/// Timeout.
pub const NROS_CPP_RET_TIMEOUT: nros_cpp_ret_t = -2;
/// Invalid argument.
pub const NROS_CPP_RET_INVALID_ARGUMENT: nros_cpp_ret_t = -3;
/// Entity not found (topic, parameter, service…).
pub const NROS_CPP_RET_NOT_FOUND: nros_cpp_ret_t = -4;
/// Already exists (duplicate declare/register).
pub const NROS_CPP_RET_ALREADY_EXISTS: nros_cpp_ret_t = -5;
/// Resource limit reached.
pub const NROS_CPP_RET_FULL: nros_cpp_ret_t = -6;
/// Not initialized.
pub const NROS_CPP_RET_NOT_INIT: nros_cpp_ret_t = -7;
/// Operation invalid in the current state (bad call sequence).
pub const NROS_CPP_RET_BAD_SEQUENCE: nros_cpp_ret_t = -8;
/// Service request/reply failed.
pub const NROS_CPP_RET_SERVICE_FAILED: nros_cpp_ret_t = -9;
/// Publish failed.
pub const NROS_CPP_RET_PUBLISH_FAILED: nros_cpp_ret_t = -10;
/// Subscription create/take failed.
pub const NROS_CPP_RET_SUBSCRIPTION_FAILED: nros_cpp_ret_t = -11;
/// Operation not allowed for this entity/backend.
pub const NROS_CPP_RET_NOT_ALLOWED: nros_cpp_ret_t = -12;
/// Request was rejected — the peer considered it and declined.
/// A goal rejected by an action server, or a QoS/ABI incompatibility.
/// Distinct from `Error`, which means the request never got that far.
pub const NROS_CPP_RET_REJECTED: nros_cpp_ret_t = -13;
/// Try again — operation not ready yet.
pub const NROS_CPP_RET_TRY_AGAIN: nros_cpp_ret_t = -14;

/// The request id a backend reports when it cannot assign one.
/// Equal to the RMW ABI's `NROS_RMW_SEQUENCE_ID_UNKNOWN` (`INT64_MIN`), spelled
/// as a literal so cbindgen emits it. A future whose request went out with it
/// is matched only while it is its client's ONE pending request.
pub const NROS_CPP_SEQUENCE_ID_UNKNOWN: i64 = -9_223_372_036_854_775_807 - 1;
const _: () = assert!(NROS_CPP_SEQUENCE_ID_UNKNOWN == nros_rmw::SEQUENCE_ID_UNKNOWN);
/// Reentrant call detected — executor is already spinning.
pub const NROS_CPP_RET_REENTRANT: nros_cpp_ret_t = -15;
/// Operation not implemented by the active backend.
pub const NROS_CPP_RET_UNSUPPORTED: nros_cpp_ret_t = -16;
/// `nros_slot::Slot::claim`: the class has no free slot, the sizing signal. The
/// same value as C's `RCLC_RET_SLOT_EXHAUSTED`.
pub const NROS_CPP_RET_SLOT_EXHAUSTED: nros_cpp_ret_t = -21;
/// `nros_slot::Slot::claim`: a slot was free, and every attempt to take it lost a
/// race; the caller may retry. The same value as C's
/// `RCLC_RET_SLOT_CONTENDED`.
pub const NROS_CPP_RET_SLOT_CONTENDED: nros_cpp_ret_t = -22;
/// A publish refused because the serialized sample is larger than its message
/// type's stated bound (the size every receiver of the type is built to hold).
/// The same number as C's `RCLC_RET_EXCEEDS_BOUND`.
pub const NROS_CPP_RET_EXCEEDS_BOUND: nros_cpp_ret_t = -23;
/// Transport / connection error (C++-space extension; rcl_ret_t stops at -16).
pub const NROS_CPP_RET_TRANSPORT_ERROR: nros_cpp_ret_t = -100;
/// A subscription's QoS depth disagrees with the depth its
/// system's contract DECLARES for that topic — and the same code
/// when its RELIABILITY or DURABILITY does; the log line names which.
///
/// The same number `rclcpp::detail::DECLARED_DEPTH_MISMATCH` carries in
/// `rclcpp/node.hpp`, which is the C++ BOOT-time half of the same check, and for
/// the reason recorded there: this is not a backend failure, it is the image
/// contradicting its own manifest, and a code that also means "the RMW said no"
/// would send the reader to the wrong half of the tree.
///
/// Reached by the C component surface as well as by C++, because
/// `nros_cpp_subscription_register` is what a C component's configure function
/// calls — C's compile-time `NROS_ASSERT_DECLARED_DEPTH` only answers where the
/// depth is a constant expression, and a `nros_cpp_qos_t` built at run time is
/// not one.
pub const NROS_CPP_RET_DECLARED_DEPTH_MISMATCH: nros_cpp_ret_t = -403;

// ============================================================================
// Inline opaque storage sizes (in u64 units)
// ============================================================================
//
// These constants define the inline storage for internal C++ FFI wrapper
// structs (CppPublisher, CppSubscription, etc.). The C++ side allocates
// buffers of this size; the runtime writes directly into them.
// Compile-time assertions in each module verify the storage is large enough.

// Opaque storage sizes computed from size_of at compile time — always exact.
// When no RMW backend is enabled (workspace-level check), placeholder values
// are used. The placeholders are never used at runtime.

const fn u64s_for<T>() -> usize {
    core::mem::size_of::<T>().div_ceil(8)
}

// With RMW backend: exact sizes from actual types.
// Phase 87.6: `CppPublisher` removed — the FFI stores an `RmwPublisher`
// handle directly, sized via `NROS_PUBLISHER_SIZE` from the `nros` probe
// (see packages/api/nros-cpp/build.rs).
// Phase 87.6: ~~`CppSubscription`~~ removed — the FFI stores an
// `RmwSubscriber` handle directly, sized via `NROS_SUBSCRIBER_SIZE` from
// the `nros` probe.
// Phase 87.6: ~~`CppServiceServer`~~ and ~~`CppServiceClient`~~ removed — the FFI
// stores `RmwServiceServer` / `RmwServiceClient` handles directly, sized
// via `NROS_SERVICE_SERVER_SIZE` / `NROS_SERVICE_CLIENT_SIZE` from the
// `nros` probe.
// Phase 87.11: `CPP_ACTION_SERVER_OPAQUE_U64S` and
// `CPP_ACTION_CLIENT_OPAQUE_U64S` removed. ActionServer/ActionClient
// storage sizes are now sourced from `nros::sizes::CppActionServerLayout`
// / `CppActionClientLayout` via the probe; see action.rs for the
// layout-mirror equality asserts.

// Phase 87.6: ~~`CPP_GUARD_HANDLE_OPAQUE_U64S`~~ removed — the C++
// `rclcpp::GuardCondition` class sizes its `storage_` from
// `NROS_GUARD_CONDITION_SIZE` (`size_of::<GuardCondition>()`
// probed from the nros rlib).

// ============================================================================
// QoS types (passed from C++ to Rust by value)
// ============================================================================

// The two sentinels — issue 1437, phase-444.
//
// These four enums carried concrete values only, which was sound while a
// `nros_cpp_qos_t` could only travel C++ -> Rust as a REQUEST. The
// `*_get_actual_qos` family reverses the direction, and a GRANT has two
// answers a request never has: `UNKNOWN` ("the backend looked and cannot
// say", upstream's `RMW_QOS_POLICY_*_UNKNOWN`, an ABSENCE) and
// `SYSTEM_DEFAULT` ("nobody stated this policy, so the middleware chose").
// Appended, never renumbered.
//
// Values are IDENTICAL to `rclcpp::ReliabilityPolicy` and its three siblings in
// `<rclcpp/qos.hpp>`, which is what lets `detail::qos_to_ffi` /
// `detail::qos_from_ffi` `static_cast` between them. That is a deliberate
// value-for-value mirror between two C++-side vocabularies — NOT the RMW
// ABI's numbering, which is skewed against both in all four enums (see
// `nros-c/src/qos.rs`'s header for the table). Nothing here may be cast to or
// from an `NROS_RMW_*` value.

/// QoS reliability policy.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum nros_cpp_qos_reliability_t {
    NROS_CPP_QOS_RELIABLE = 0,
    NROS_CPP_QOS_BEST_EFFORT = 1,
    /// Nobody stated a reliability policy — the middleware chose.
    NROS_CPP_QOS_RELIABILITY_SYSTEM_DEFAULT = 2,
    /// The backend could not determine this policy. An absence, never a
    /// request.
    NROS_CPP_QOS_RELIABILITY_UNKNOWN = 3,
    /// Resolve at creation against the discovered graph —
    /// `rclcpp::ReliabilityPolicy::BestAvailable`. A request, never a grant.
    NROS_CPP_QOS_RELIABILITY_BEST_AVAILABLE = 4,
}

/// QoS durability policy.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum nros_cpp_qos_durability_t {
    NROS_CPP_QOS_VOLATILE = 0,
    NROS_CPP_QOS_TRANSIENT_LOCAL = 1,
    /// Nobody stated a durability policy — the middleware chose.
    NROS_CPP_QOS_DURABILITY_SYSTEM_DEFAULT = 2,
    /// The backend could not determine this policy.
    NROS_CPP_QOS_DURABILITY_UNKNOWN = 3,
    /// Resolve at creation against the discovered graph.
    NROS_CPP_QOS_DURABILITY_BEST_AVAILABLE = 4,
}

/// QoS history policy.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum nros_cpp_qos_history_t {
    NROS_CPP_QOS_KEEP_LAST = 0,
    NROS_CPP_QOS_KEEP_ALL = 1,
    /// Nobody stated a history policy — the middleware chose.
    NROS_CPP_QOS_HISTORY_SYSTEM_DEFAULT = 2,
    /// The backend could not determine this policy.
    NROS_CPP_QOS_HISTORY_UNKNOWN = 3,
}

/// QoS liveliness policy. Matches DDS `LIVELINESS`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum nros_cpp_qos_liveliness_t {
    /// Also the "nobody stated a liveliness policy" slot — discriminant 0 is
    /// what the RMW ABI spells `SYSTEM_DEFAULT`, so this enum gains no
    /// separate one.
    NROS_CPP_QOS_LIVELINESS_NONE = 0,
    NROS_CPP_QOS_LIVELINESS_AUTOMATIC = 1,
    NROS_CPP_QOS_LIVELINESS_MANUAL_BY_TOPIC = 2,
    NROS_CPP_QOS_LIVELINESS_MANUAL_BY_NODE = 3,
    /// The backend could not determine this policy.
    NROS_CPP_QOS_LIVELINESS_UNKNOWN = 4,
    /// Resolve at creation against the discovered graph.
    NROS_CPP_QOS_LIVELINESS_BEST_AVAILABLE = 5,
}

/// QoS settings (passed by value from C++).
///
/// Full DDS-shaped QoS surface. The four core fields
/// (`reliability`, `durability`, `history`, `depth`) plus extended
/// policies (`liveliness_kind`, `deadline_ms`, `lifespan_ms`,
/// `liveliness_lease_ms`, `avoid_ros_namespace_conventions`) match
/// `rclc_qos_t` (C API) and `QoSProfile` (Rust API).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_qos_t {
    pub reliability: nros_cpp_qos_reliability_t,
    pub durability: nros_cpp_qos_durability_t,
    pub history: nros_cpp_qos_history_t,
    pub liveliness_kind: nros_cpp_qos_liveliness_t,
    pub depth: c_int,
    /// Subscriber max-inter-arrival / publisher offered-rate, ms.
    /// `0` = infinite (no deadline check).
    pub deadline_ms: u32,
    /// Sample expiry, ms. `0` = infinite.
    pub lifespan_ms: u32,
    /// Liveliness lease, ms. `0` = infinite.
    pub liveliness_lease_ms: u32,
    /// If non-zero, topic-name encoding skips the `/rt/` ROS prefix.
    pub avoid_ros_namespace_conventions: u8,
    /// Publisher-side "express" hint: if non-zero, this
    /// publisher's samples bypass transport tx batching. A transport hint,
    /// not a DDS policy; ignored on subscriptions.
    pub tx_express: u8,
}

impl nros_cpp_qos_t {
    pub(crate) fn to_qos_settings(self) -> nros_rmw::QoSProfile {
        use nros_rmw::{
            QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy, QoSReliabilityPolicy,
        };

        nros_rmw::QoSProfile {
            reliability: match self.reliability {
                nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABLE => QoSReliabilityPolicy::Reliable,
                nros_cpp_qos_reliability_t::NROS_CPP_QOS_BEST_EFFORT => {
                    QoSReliabilityPolicy::BestEffort
                }
                nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABILITY_SYSTEM_DEFAULT => {
                    QoSReliabilityPolicy::SystemDefault
                }
                nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABILITY_UNKNOWN => {
                    QoSReliabilityPolicy::Unknown
                }
                nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABILITY_BEST_AVAILABLE => {
                    QoSReliabilityPolicy::BestAvailable
                }
            },
            durability: match self.durability {
                nros_cpp_qos_durability_t::NROS_CPP_QOS_VOLATILE => QoSDurabilityPolicy::Volatile,
                nros_cpp_qos_durability_t::NROS_CPP_QOS_TRANSIENT_LOCAL => {
                    QoSDurabilityPolicy::TransientLocal
                }
                nros_cpp_qos_durability_t::NROS_CPP_QOS_DURABILITY_SYSTEM_DEFAULT => {
                    QoSDurabilityPolicy::SystemDefault
                }
                nros_cpp_qos_durability_t::NROS_CPP_QOS_DURABILITY_UNKNOWN => {
                    QoSDurabilityPolicy::Unknown
                }
                nros_cpp_qos_durability_t::NROS_CPP_QOS_DURABILITY_BEST_AVAILABLE => {
                    QoSDurabilityPolicy::BestAvailable
                }
            },
            history: match self.history {
                nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_LAST => QoSHistoryPolicy::KeepLast,
                nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_ALL => QoSHistoryPolicy::KeepAll,
                nros_cpp_qos_history_t::NROS_CPP_QOS_HISTORY_SYSTEM_DEFAULT => {
                    QoSHistoryPolicy::SystemDefault
                }
                nros_cpp_qos_history_t::NROS_CPP_QOS_HISTORY_UNKNOWN => QoSHistoryPolicy::Unknown,
            },
            liveliness_kind: match self.liveliness_kind {
                nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_NONE => {
                    QoSLivelinessPolicy::None
                }
                nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_AUTOMATIC => {
                    QoSLivelinessPolicy::Automatic
                }
                nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_MANUAL_BY_TOPIC => {
                    QoSLivelinessPolicy::ManualByTopic
                }
                nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_MANUAL_BY_NODE => {
                    QoSLivelinessPolicy::ManualByNode
                }
                nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_UNKNOWN => {
                    QoSLivelinessPolicy::Unknown
                }
                nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_BEST_AVAILABLE => {
                    QoSLivelinessPolicy::BestAvailable
                }
            },
            depth: self.depth as u32,
            deadline_ms: self.deadline_ms,
            lifespan_ms: self.lifespan_ms,
            liveliness_lease_ms: self.liveliness_lease_ms,
            avoid_ros_namespace_conventions: self.avoid_ros_namespace_conventions != 0,
            tx_express: self.tx_express != 0,
        }
    }

    /// The C++-FFI spelling of a profile that came OUT of the transport —
    /// issue 1437, the inverse of [`to_qos_settings`](Self::to_qos_settings).
    ///
    /// Written for the `*_get_actual_qos` family, which is the only direction
    /// that produces one. Total over `QoSProfile`, including the two answers
    /// only a grant can carry: folding either onto a concrete policy would
    /// report a value where the backend reported an absence.
    pub(crate) fn from_qos_settings(qos: nros_rmw::QoSProfile) -> Self {
        use nros_rmw::{
            QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy, QoSReliabilityPolicy,
        };

        Self {
            reliability: match qos.reliability {
                QoSReliabilityPolicy::Reliable => nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABLE,
                QoSReliabilityPolicy::BestEffort => {
                    nros_cpp_qos_reliability_t::NROS_CPP_QOS_BEST_EFFORT
                }
                QoSReliabilityPolicy::SystemDefault => {
                    nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABILITY_SYSTEM_DEFAULT
                }
                QoSReliabilityPolicy::Unknown => {
                    nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABILITY_UNKNOWN
                }
                // issue 1973 — the runtime resolves it before any backend, so
                // no grant carries it; the conversion stays total regardless.
                QoSReliabilityPolicy::BestAvailable => {
                    nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABILITY_BEST_AVAILABLE
                }
            },
            durability: match qos.durability {
                QoSDurabilityPolicy::Volatile => nros_cpp_qos_durability_t::NROS_CPP_QOS_VOLATILE,
                QoSDurabilityPolicy::TransientLocal => {
                    nros_cpp_qos_durability_t::NROS_CPP_QOS_TRANSIENT_LOCAL
                }
                QoSDurabilityPolicy::SystemDefault => {
                    nros_cpp_qos_durability_t::NROS_CPP_QOS_DURABILITY_SYSTEM_DEFAULT
                }
                QoSDurabilityPolicy::Unknown => {
                    nros_cpp_qos_durability_t::NROS_CPP_QOS_DURABILITY_UNKNOWN
                }
                QoSDurabilityPolicy::BestAvailable => {
                    nros_cpp_qos_durability_t::NROS_CPP_QOS_DURABILITY_BEST_AVAILABLE
                }
            },
            history: match qos.history {
                QoSHistoryPolicy::KeepLast => nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_LAST,
                QoSHistoryPolicy::KeepAll => nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_ALL,
                QoSHistoryPolicy::SystemDefault => {
                    nros_cpp_qos_history_t::NROS_CPP_QOS_HISTORY_SYSTEM_DEFAULT
                }
                QoSHistoryPolicy::Unknown => nros_cpp_qos_history_t::NROS_CPP_QOS_HISTORY_UNKNOWN,
            },
            liveliness_kind: match qos.liveliness_kind {
                QoSLivelinessPolicy::None => {
                    nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_NONE
                }
                QoSLivelinessPolicy::Automatic => {
                    nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_AUTOMATIC
                }
                QoSLivelinessPolicy::ManualByTopic => {
                    nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_MANUAL_BY_TOPIC
                }
                QoSLivelinessPolicy::ManualByNode => {
                    nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_MANUAL_BY_NODE
                }
                QoSLivelinessPolicy::Unknown => {
                    nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_UNKNOWN
                }
                QoSLivelinessPolicy::BestAvailable => {
                    nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_BEST_AVAILABLE
                }
            },
            // A runtime read-back, so `c_int::MAX` saturates rather than
            // wrapping into a negative queue depth. No in-tree backend can
            // reach it; a future one must not get it silently wrong.
            depth: if qos.depth > c_int::MAX as u32 {
                c_int::MAX
            } else {
                qos.depth as c_int
            },
            deadline_ms: qos.deadline_ms,
            lifespan_ms: qos.lifespan_ms,
            liveliness_lease_ms: qos.liveliness_lease_ms,
            avoid_ros_namespace_conventions: u8::from(qos.avoid_ros_namespace_conventions),
            tx_express: u8::from(qos.tx_express),
        }
    }
}

// ============================================================================
// Build-time configuration
// ============================================================================

mod executor_config {
    include!(concat!(env!("OUT_DIR"), "/nros_cpp_ffi_config.rs"));
}
pub use executor_config::CPP_EXECUTOR_OPAQUE_U64S;

// Compile-time asserts that the auto-generated C-side STORAGE macros
// are large enough for their Rust counterparts. If a Rust type grows
// past the estimate emitted by build.rs, compilation fails with a
// clear error instead of silently overflowing caller-provided storage.
#[cfg(feature = "rmw-cffi")]
const _: () = {
    // Phase 87.6: `CppPublisher`, ~~`CppSubscription`~~, ~~`CppServiceServer`~~,
    // and ~~`CppServiceClient`~~ assertions removed — all four now use
    // thin-wrapper storage sized from the Rust SSoT (`NROS_*_SIZE`
    // probes in the generated header).
    // Phase 87.6: `GuardCondition` assertion removed — storage
    // sized from `NROS_GUARD_CONDITION_SIZE` (probed).
};

// ============================================================================
// Executor handle (alloc-free — caller provides inline storage)
// ============================================================================

/// The concrete nros-node executor type used by the C++ FFI.
///
/// phase-271 — the executor now borrows its per-entry storage
/// (`Executor<'static>`); the C++ API keeps it heap-free by carving that backing
/// from the [`backing`](CppContext::backing) tail of the SAME pinned `CppContext`
/// buffer (see there).
#[cfg(feature = "rmw-cffi")]
pub(crate) type CppExecutor = nros_node::Executor<'static>;

/// `u64` words of per-entry backing the inline executor carves from its
/// `CppContext` buffer (default sizing).
#[cfg(feature = "rmw-cffi")]
pub(crate) const CPP_EXECUTOR_BACKING_U64S: usize = nros_node::INLINE_BACKING_U64S;

/// Context wrapping the executor and the domain ID.
///
/// The executor doesn't store domain_id itself — it's consumed during
/// session open. We keep it here so publisher/subscription creation
/// can pass the correct value to `TopicInfo::with_domain()`.
///
/// phase-271 — `backing` is the executor's per-entry storage, carved in place by
/// `nros_cpp_init`. `executor` borrows it (a self-borrow within this struct);
/// sound because the buffer is pinned (caller-owned, initialised in place, only
/// reached through a stable `*mut CppContext`, never moved).
///
/// Issue 1535 — `repr(C)`, so the layout is a CONTRACT rather than whatever
/// rustc picked. The `tag` sits at offset 0 (asserted below), which is what lets
/// a reader that only knows the handle is a `void*` — this crate's
/// [`cpp_ctx_checked`] AND `nros::executor_handle::check_executor_handle` —
/// tell a context from a bare `Executor`. The executor is therefore NOT at
/// offset 0, and nothing may cast this handle to one: a Rust component install
/// takes `nros_cpp_executor_inner(handle)`. Before this was `repr(C)` the
/// generated C++ entry DID cast it, and it worked exactly as long as rustc put
/// `executor` first — the mixed Zephyr image is the layout where it did not.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
pub(crate) struct CppContext {
    /// Issue 0436 — handle type tag, FIRST so it can be read before the struct is
    /// trusted. `nros_cpp_init`/`_init_multi` stamp it; every entry point that
    /// takes a `void*` executor handle checks it.
    ///
    /// Two different structs used to travel as `void*`: this one and
    /// `nros-bridge`'s `ExecutorBox` (from `rclc_init_multi`). Both begin with the
    /// SAME `Executor<'static>`, so a mixed-up handle READ correctly and then wrote
    /// this struct's later fields over the other's `Vec` — memory corruption, seen
    /// as PX4 dumping core. A tag turns that into a clean error.
    pub(crate) tag: u64,
    /// phase-492 W4 — the executor, which lives in [`c`](Self::c)'s inline
    /// storage. A reference into this same pinned buffer (the self-borrow the
    /// executor's backing already was), written once by [`write_context`], so
    /// every `ctx.executor` reads as before. Dropped by `nros_cpp_fini`, never
    /// by the struct's drop glue (a reference has none).
    pub(crate) executor: &'static mut CppExecutor,
    pub(crate) domain_id: u32,
    /// Issue 1635 — the `/diagnostics` reporter this executor's contract
    /// monitors publish through, armed by `nros_cpp_install_monitors` when the
    /// image installs a non-empty table. `None` for an uncontracted image.
    #[cfg(feature = "rmw-cffi")]
    pub(crate) diag: Option<DiagSink>,
    /// phase-509 P9b -- the node the last launch seed named and the index it
    /// landed on (`nros_cpp_declare_node_param`), so a seed for
    /// another node on that same index is refused (that node was never built).
    pub(crate) seed_next: SeedNext,
    /// phase-492 W4 — the C API's face of this same executor. The executor and
    /// its carved backing live in `c._opaque` exactly where `rclc_executor_init`
    /// puts them (`nros_node::ExecutorInlineStorage`), so there is one executor
    /// object whichever language hosts it: a C component hosted here is handed
    /// `&c` (`nros_cpp_node_bind_c`) and registers through the C API on the
    /// executor this context spins. `c.in_dispatch` is the reentrancy guard for
    /// both bindings — `true` while a spin is dispatching, checked by the
    /// blocking helpers (`Client::call`, `rclc_client_call`, ...) so one called
    /// from a callback returns REENTRANT instead of aliasing `&mut Executor`
    /// (issue 0290).
    pub(crate) c: nros_c::rclc_executor_t,
    // Issue 2845.
    /// The executor's own session, OUTSIDE `c`: the C executor's `_opaque`
    /// stays the size C sizes it, and the session a sched task borrows is
    /// derived from this slot by raw projection, not from the executor.
    /// Written by the owning open; only ever reached through
    /// `addr_of_mut!((*ctx_ptr).session_slot)`.
    pub(crate) session_slot: nros_node::OwnedSessionSlot,
}

/// phase-509 P9b -- the last launch seed's node and the index it landed on
/// (see [`CppContext::seed_next`]). Plain bytes: the context is `repr(C)`
/// storage the caller owns, written in place by [`write_context`].
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
pub(crate) struct SeedNext {
    name: [u8; 64],
    len: u8,
    index: u8,
    set: bool,
}

#[cfg(feature = "rmw-cffi")]
impl SeedNext {
    pub(crate) const EMPTY: Self = Self {
        name: [0u8; 64],
        len: 0,
        index: 0,
        set: false,
    };

    /// The last seed's node and index, if there was one.
    #[allow(dead_code)] // read only with `param-store`
    pub(crate) fn get(&self) -> Option<(&str, u8)> {
        if !self.set {
            return None;
        }
        core::str::from_utf8(&self.name[..usize::from(self.len)])
            .ok()
            .map(|n| (n, self.index))
    }

    /// Record a seed; `false` for a node name too long to hold.
    #[allow(dead_code)] // written only with `param-store`
    pub(crate) fn set(&mut self, name: &str, index: u8) -> bool {
        let Ok(len) = u8::try_from(name.len()) else {
            return false;
        };
        if name.len() > self.name.len() {
            return false;
        }
        self.name[..name.len()].copy_from_slice(name.as_bytes());
        self.len = len;
        self.index = index;
        self.set = true;
        true
    }
}

/// Issue 1635 — write every field of a freshly opened [`CppContext`] but the
/// backing (which the executor already borrows), stamping the tag LAST.
///
/// THE one constructor body. There were three, and the comment beside the
/// third recorded what that cost: `tag` (issue 0436) and `in_dispatch` (issue
/// 0290 -> 0387) were each added at two of the three sites and missed at the
/// one that built every borrowed-sched-task executor. A new field goes here.
///
/// # Safety
/// `ctx_ptr` points at writable `CppContext` storage whose `backing` the
/// `executor` borrows; nothing else may read the struct until this returns.
#[cfg(feature = "rmw-cffi")]
pub(crate) unsafe fn write_context(
    ctx_ptr: *mut CppContext,
    executor: CppExecutor,
    domain_id: u32,
) {
    unsafe {
        // phase-492 W4 — the C header first (it also clears `in_dispatch`),
        // then the executor into the inline slot whose backing it already
        // borrows (`inline_backing`), then the reference to it.
        let inline = nros_c::host_executor_init(core::ptr::addr_of_mut!((*ctx_ptr).c));
        let slot = core::ptr::addr_of_mut!((*inline).exec) as *mut CppExecutor;
        core::ptr::write(slot, executor);
        core::ptr::write(core::ptr::addr_of_mut!((*ctx_ptr).executor), &mut *slot);
        core::ptr::write(core::ptr::addr_of_mut!((*ctx_ptr).domain_id), domain_id);
        core::ptr::write(core::ptr::addr_of_mut!((*ctx_ptr).diag), None);
        core::ptr::write(
            core::ptr::addr_of_mut!((*ctx_ptr).seed_next),
            SeedNext::EMPTY,
        );
        // LAST: the tag means "fully initialised" (issue 0436).
        core::ptr::write(core::ptr::addr_of_mut!((*ctx_ptr).tag), CPP_CONTEXT_TAG);
    }
}

/// phase-492 W4 — the executor's carved backing: the tail of the inline
/// storage in the embedded `rclc_executor_t` (`CppContext::c`), the region
/// `rclc_executor_init` carves for a C executor.
///
/// # Safety
/// `ctx_ptr` points at caller storage for a `CppContext` that outlives the
/// executor (`nros_cpp_init`'s contract).
#[cfg(feature = "rmw-cffi")]
pub(crate) unsafe fn inline_backing(
    ctx_ptr: *mut CppContext,
) -> &'static mut [core::mem::MaybeUninit<u64>] {
    unsafe {
        let inline =
            core::ptr::addr_of_mut!((*ctx_ptr).c._opaque) as *mut nros_node::ExecutorInlineStorage;
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!((*inline).backing) as *mut core::mem::MaybeUninit<u64>,
            CPP_EXECUTOR_BACKING_U64S,
        )
    }
}

/// RAII guard: marks the context as dispatching for the duration of a spin and
/// clears the flag on drop, so an early return can't leave it stuck.
///
/// Borrows only the FLAG, not the whole context — callers split-borrow the
/// executor alongside it (`let CppContext { executor, in_dispatch, .. } = ctx`).
/// That keeps the guard independently testable: it needs a `&mut bool`, not a
/// live `Executor`.
// NOT gated on `rmw-cffi`: this is pure flag logic with no FFI dependency, and
// the `rmw-cffi` lib-test target does not link on the host (it needs a platform
// impl for `nros_platform_sleep_ms`). Keeping the guard feature-independent is
// what lets `dispatch_guard_tests` actually RUN in the default test lane
// instead of being silently skipped.
#[allow(dead_code)]
pub(crate) struct DispatchGuard<'a> {
    flag: &'a mut bool,
}

impl<'a> DispatchGuard<'a> {
    /// `None` when a spin is already in progress — the caller must NOT spin.
    #[allow(dead_code)]
    pub(crate) fn enter(flag: &'a mut bool) -> Option<Self> {
        if *flag {
            return None;
        }
        *flag = true;
        Some(Self { flag })
    }
}

impl Drop for DispatchGuard<'_> {
    fn drop(&mut self) {
        *self.flag = false;
    }
}

/// [`DispatchGuard`] over a RAW flag, for a blocking helper that spins
/// (RFC-0108 D9, issue 2675): the flag lives in the context, and a callback
/// the spin runs may derive the context again through its handle, so no
/// reference into it may be held across the spin.
#[cfg(feature = "rmw-cffi")]
pub(crate) struct RawDispatchGuard {
    flag: *mut bool,
}

#[cfg(feature = "rmw-cffi")]
impl RawDispatchGuard {
    /// `None` when the calling thread is already in a callback of `exec` --
    /// the caller must NOT spin. That is the context's `in_dispatch` flag (an
    /// owned pass, set by this guard), or, #5771, the executor's per-thread
    /// answer: a level's band pass sets no flag, so a callback on a level
    /// thread is known only to the executor
    /// (`Executor::calling_thread_in_user_code`).
    ///
    /// # Safety
    /// `flag` points at a live context's `in_dispatch` and `exec` at its live
    /// executor, both read (and the flag written) only under the executor
    /// lock the caller holds for the guard's life.
    pub(crate) unsafe fn enter(flag: *mut bool, exec: *const CppExecutor) -> Option<Self> {
        // SAFETY: the caller's contract.
        if unsafe { flag.read() } || unsafe { CppExecutor::calling_thread_in_user_code(exec) } {
            return None;
        }
        // SAFETY: as above.
        unsafe { flag.write(true) };
        Some(Self { flag })
    }
}

#[cfg(feature = "rmw-cffi")]
impl Drop for RawDispatchGuard {
    fn drop(&mut self) {
        // SAFETY: `enter`'s contract; the lock is still held.
        unsafe { self.flag.write(false) };
    }
}

/// Issue 0436 — marks a buffer as an nros-cpp executor context. Value is
/// arbitrary but must not be a plausible pointer or small integer.
///
/// Issue 1535 — defined in `nros`, because the Rust install seam there reads it
/// too (to refuse a context handed over where an `Executor` belongs).
#[cfg(feature = "rmw-cffi")]
pub(crate) const CPP_CONTEXT_TAG: u64 = nros::executor_handle::CPP_CONTEXT_TAG;

// Issue 1535 — the tag is the FIRST word of a context, so a reader holding only
// a `void*` can classify it. `repr(C)` makes this true; the assert keeps it true.
#[cfg(feature = "rmw-cffi")]
const _: () = assert!(core::mem::offset_of!(CppContext, tag) == 0);

/// The `Executor` inside an nros-cpp executor handle, for a seam
/// that takes a BARE `*mut Executor<'static>`: a Rust component's
/// `__nros_component_<pkg>_install(node, executor, self, ...)`.
///
/// `rclcpp::global_handle()` and every sched task's `executor` are `CppContext`s, and
/// the executor is not at the handle's address: it lives in
/// the embedded `rclc_executor_t`'s storage and the context holds a REFERENCE
/// to it (`CppContext::executor`), so this follows that reference. Taking the
/// field's own address instead hands the Rust side a pointer to the reference
/// -- the mixed workspace's Rust component then registered into garbage. The generated
/// C++ entry calls this before every Rust install; the install refuses an
/// unwrapped context (`-4`).
///
/// Returns NULL for a null handle or a buffer that is not a live context.
///
/// # Safety
/// `handle` must be null or point to a readable 8-byte-aligned allocation (see
/// [`cpp_ctx_checked`]).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_inner(handle: *mut c_void) -> *mut c_void {
    match unsafe { cpp_ctx_checked(handle) } {
        Some(mut ctx) => core::ptr::from_mut::<CppExecutor>(&mut *ctx.executor).cast(),
        None => core::ptr::null_mut(),
    }
}

/// Give a C component its C-API handles: `node_out` (an
/// `rcl_node_t *`) becomes the node this host created, and `*executor_out` is
/// set to the host's executor as an `rclc_executor_t *` — the one embedded in
/// the context (`CppContext::c`), not a copy. The node's QoS-override table
/// carries across.
///
/// The generated component seam (`RCLC_C_COMPONENT`) calls this before the
/// component's `configure`, so a C component is written against the C API
/// alone and `nros_cpp_*` stays the C++ binding's. `node_out` must live as long
/// as the host spins — the seam keeps it in static storage. Typed `void *` so
/// this header does not pull in the C API's.
///
/// # Safety
/// `node` must be a live node from `nros_cpp_node_create*`; `node_out` valid
/// for writes of an `rcl_node_t`; `executor_out` valid for a pointer write.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_bind_c(
    node: *const nros_cpp_node_t,
    node_out: *mut c_void,
    executor_out: *mut *mut c_void,
) -> nros_cpp_ret_t {
    let Some(node) = (unsafe { node.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(id) = node_id_opt(node) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(node.executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if node_out.is_null() || executor_out.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let c = core::ptr::addr_of_mut!(ctx.c);
    let node_out = node_out.cast::<nros_c::rcl_node_t>();
    if unsafe { nros_c::bind_host_node(c, id, node_out) } != nros_c::RCL_RET_OK {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // The two override rows are one layout, asserted below; the table's
    // storage is the entry's, static, so the pointer carries across as is.
    unsafe {
        (*node_out).qos_overrides = node.qos_overrides.cast();
        (*node_out).qos_overrides_len = node.qos_overrides_len;
        *executor_out = c.cast();
    }
    NROS_CPP_RET_OK
}

#[cfg(feature = "rmw-cffi")]
const _: () = {
    assert!(
        core::mem::size_of::<nros_cpp_qos_override_t>()
            == core::mem::size_of::<nros_c::rclc_qos_override_t>()
    );
    assert!(
        core::mem::align_of::<nros_cpp_qos_override_t>()
            == core::mem::align_of::<nros_c::rclc_qos_override_t>()
    );
};

/// Issue 0436 — validate a caller-supplied executor handle before treating it as a
/// [`CppContext`]. Returns `None` for null or for a buffer this crate did not
/// stamp (e.g. an `rclc_init_multi` bridge handle).
///
/// # Safety
/// `handle` must either be null or point to a readable 8-byte-aligned allocation.
///
/// phase-509 P9b (RFC-0108 "As built in P9b") -- the context comes back as a
/// [`CtxRef`] that HOLDS the executor's lock for as long as the caller uses
/// it: the lock is taken before the `&mut` exists and given back when the
/// `CtxRef` drops, so no two threads ever hold a reference to one context at
/// once. An executor with no lock installed (every one-level image) takes no
/// lock and behaves exactly as before.
#[cfg(feature = "rmw-cffi")]
pub(crate) unsafe fn cpp_ctx_checked<'a>(handle: *mut c_void) -> Option<CtxRef<'a>> {
    if handle.is_null() {
        return None;
    }
    let ctx = handle as *mut CppContext;
    // Read ONLY the tag until it is proven to be ours.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) } != CPP_CONTEXT_TAG {
        return None;
    }
    // SAFETY (RFC-0108 "As built in P9b", ownership): the executor pointer is
    // read as a raw pointer, creating no reference, and the lock is taken
    // through it BEFORE the context's `&mut` below exists. The `executor`
    // field is written once at open, before any second thread can hold the
    // handle.
    let exec = unsafe {
        core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *const CppExecutor)
    };
    let guard = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
    // SAFETY: the tag proved the handle is a context this crate stamped, and
    // the lock (when installed) makes this the only live reference to it.
    Some(CtxRef {
        ctx,
        _life: core::marker::PhantomData,
        _guard: guard,
    })
}

/// phase-509 P9b -- [`cpp_ctx_checked`] for a handle an entity stored at its
/// creation (`node_ref.executor`, `client.executor_ptr`), which was checked
/// then: the same lock, taken before the reference exists, without the tag
/// re-check those call sites never made.
///
/// # Safety
/// `handle` points at a live context this crate stamped.
#[cfg(feature = "rmw-cffi")]
pub(crate) unsafe fn cpp_ctx_locked<'a>(handle: *mut c_void) -> CtxRef<'a> {
    let ctx = handle as *mut CppContext;
    // SAFETY: as `cpp_ctx_checked`: a raw read of the executor pointer, then
    // the lock, then the only reference.
    let exec = unsafe {
        core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *const CppExecutor)
    };
    let guard = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
    CtxRef {
        ctx,
        _life: core::marker::PhantomData,
        _guard: guard,
    }
}

/// phase-509 P9b -- an object inside the executor (an arena entry's core or
/// client) handed back by a lookup, together with the executor lock the
/// lookup took: the object is used while the lock is still held, and the lock
/// is given back when this drops. `ctx` is `None` for an object that lives
/// outside the executor (caller storage), which needs no lock.
#[cfg(feature = "rmw-cffi")]
pub(crate) struct Locked<'a, T: ?Sized> {
    ptr: *mut T,
    _ctx: Option<CtxRef<'a>>,
}

#[cfg(feature = "rmw-cffi")]
impl<'a, T: ?Sized> Locked<'a, T> {
    /// # Safety
    /// `ptr` is valid for as long as `ctx` holds the lock (or, with `None`,
    /// for `'a`), and nothing else references it meanwhile.
    pub(crate) unsafe fn new(ptr: *mut T, ctx: Option<CtxRef<'a>>) -> Self {
        Self { ptr, _ctx: ctx }
    }
}

#[cfg(feature = "rmw-cffi")]
impl<T: ?Sized> core::ops::Deref for Locked<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: `new`'s contract -- valid while the lock is held.
        unsafe { &*self.ptr }
    }
}

#[cfg(feature = "rmw-cffi")]
impl<T: ?Sized> core::ops::DerefMut for Locked<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as `deref`; `&mut self` makes this the only use.
        unsafe { &mut *self.ptr }
    }
}

/// phase-509 P9b -- a context reference that holds the executor's lock (see
/// [`cpp_ctx_checked`]). Derefs to the [`CppContext`]; the lock is given back
/// when it drops, after the reference's last use.
#[cfg(feature = "rmw-cffi")]
pub(crate) struct CtxRef<'a> {
    // RFC-0108 D9 (issue 2675) -- a RAW pointer, not `&'a mut CppContext`:
    // a reference held for the life of an entry would be live across any
    // callback a spin inside that entry runs, and a callback that calls back
    // in through the handle would alias it. Each deref derives a fresh
    // reference instead.
    ctx: *mut CppContext,
    _guard: nros_node::executor::exec_lock::ExecGuard,
    _life: core::marker::PhantomData<&'a mut CppContext>,
}

#[cfg(feature = "rmw-cffi")]
impl CtxRef<'_> {
    /// The context's `in_dispatch` flag as a raw pointer, for a blocking
    /// helper that spins: the pass must hold no reference into the context
    /// across the callbacks it runs (`Executor::spin_once_raw`). The lock
    /// stays held while `self` lives.
    pub(crate) fn in_dispatch_ptr(&self) -> *mut bool {
        // SAFETY: `ctx` is the live context this guard locked; a place
        // projection, no reference.
        unsafe { core::ptr::addr_of_mut!((*self.ctx).c.in_dispatch) }
    }

    /// Phase-573 W3 (RFC-0108 D9) -- the refusal for an entry that does not
    /// spin but must not run inside a callback. An entry that spins takes
    /// [`RawDispatchGuard`] instead, which refuses the same way and holds the
    /// flag for the pass. Nothing else reads the flag
    /// (`check-ffi-executor-derive`).
    pub(crate) fn refuse_in_dispatch(&self) -> Result<(), nros_cpp_ret_t> {
        // SAFETY: `in_dispatch_ptr`'s place, read under the lock `self` holds;
        // #5771 -- and the executor's per-thread answer, under the same lock
        // (see `RawDispatchGuard::enter`).
        if unsafe { self.in_dispatch_ptr().read() }
            || unsafe { CppExecutor::calling_thread_in_user_code(self.exec_ptr()) }
        {
            Err(NROS_CPP_RET_REENTRANT)
        } else {
            Ok(())
        }
    }

    /// The context's executor as a raw pointer (see `in_dispatch_ptr`).
    pub(crate) fn exec_ptr(&self) -> *mut CppExecutor {
        // SAFETY: `ctx` is the live context this guard locked; a raw read of
        // the executor field (a pointer written once at open), no reference.
        unsafe {
            core::ptr::read(core::ptr::addr_of!((*self.ctx).executor) as *const *mut CppExecutor)
        }
    }
}

#[cfg(feature = "rmw-cffi")]
impl core::ops::Deref for CtxRef<'_> {
    type Target = CppContext;
    fn deref(&self) -> &CppContext {
        // SAFETY: the lock this guard holds; a fresh reference per deref.
        unsafe { &*self.ctx }
    }
}

#[cfg(feature = "rmw-cffi")]
impl core::ops::DerefMut for CtxRef<'_> {
    fn deref_mut(&mut self) -> &mut CppContext {
        // SAFETY: as `deref`.
        unsafe { &mut *self.ctx }
    }
}

/// Issue 1667 — the ONE body behind every `nros_cpp_*_release` that takes a
/// dispatch handle: resolve the executor, rebuild the generation-carrying
/// handle, and release through `release`, which names the entry KIND (a handle
/// of the wrong kind is refused, touching nothing).
///
/// Safe on a stale or copied handle: once the entry is released every copy
/// answers `NROS_CPP_RET_ERROR`, and none reaches the slot's next occupant. Safe
/// from inside the entry's own callback: the executor defers the release until
/// the callback returns.
///
/// # Safety
/// `executor_handle` must be null or a valid executor handle (one
/// `nros_cpp_fini` already finalised is refused).
#[cfg(feature = "rmw-cffi")]
pub(crate) unsafe fn release_dispatch_entry(
    executor_handle: *mut c_void,
    handle_id: usize,
    release: unsafe fn(&mut CppExecutor, nros_node::HandleId) -> bool,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor_handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let id = nros_node::HandleId::from_raw(handle_id);
    // SAFETY: every C++ path to this slot goes through a generation-checked
    // handle, so none reaches its next occupant.
    if unsafe { release(ctx.executor, id) } {
        NROS_CPP_RET_OK
    } else {
        NROS_CPP_RET_ERROR
    }
}

// Compile-time assertion: inline storage must fit CppContext (executor + domain
// + carved backing).
#[cfg(feature = "rmw-cffi")]
// issue 0665
const _: () = assert!(
    core::mem::size_of::<CppContext>() <= CPP_EXECUTOR_OPAQUE_U64S * core::mem::size_of::<u64>(),
    "CPP_EXECUTOR_OPAQUE_U64S too small for CppContext — this is a MEASUREMENT, not a budget. The stated size is \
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

// ============================================================================
// Init / Fini
// ============================================================================

/// Initialize an nros executor session.
///
/// Opens a middleware connection and writes the executor context directly
/// into caller-provided storage (no heap allocation).
///
/// # Parameters
/// * `locator` — Middleware locator (e.g., `"tcp/127.0.0.1:7447"`), or NULL for default.
/// * `domain_id` — ROS domain ID (0–232).
/// * `node_name` — Node name (null-terminated string). Must not be NULL.
/// * `namespace` — Node namespace (null-terminated string), or NULL for `"/"`.
/// * `storage` — Pointer to caller-provided storage (at least `CPP_EXECUTOR_OPAQUE_U64S * 8` bytes,
///   aligned to 8 bytes). The executor is written directly into this buffer.
///
/// # Safety
/// * `node_name` must be a valid null-terminated string.
/// * `locator` and `namespace` must be valid null-terminated strings or NULL.
/// * `storage` must be a valid pointer to appropriately sized and aligned storage.
///
/// # Returns
/// `NROS_CPP_RET_OK` on success, error code otherwise.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_init(
    locator: *const c_char,
    domain_id: u8,
    node_name: *const c_char,
    namespace: *const c_char,
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    // Issue 1050 defect (3) — NULL selector, i.e. "this image names no
    // backend"; the registry's single entry resolves, and an ambiguous registry
    // is now refused instead of taking whichever backend registered first.
    unsafe {
        nros_cpp_init_rmw(
            core::ptr::null(),
            locator,
            domain_id,
            node_name,
            namespace,
            storage,
        )
    }
}

/// [`nros_cpp_init`] with an explicit RMW selector.
///
/// `rmw` is the BAKED rung of precedence model A: a hosted
/// `$NROS_RMW` still wins, and a NULL selector leaves the choice to the
/// registry, which resolves only when exactly one backend is registered.
///
/// It exists because `rmw` was the ONE field of `ExecutorConfig` with no baked
/// rung — resolvable from the process environment and from nowhere else. An
/// image that knows which backend it wants (a PX4 module declaring
/// `BACKENDS uorb`, any C++ entry built against one RMW, any RTOS target with
/// no environment to read) could not say so, and got whichever backend's
/// `.init_array` ctor ran first. On hosted POSIX that is the archive's
/// backend, not the image's.
///
/// Additive rather than a sixth parameter on `nros_cpp_init`: that symbol is
/// called by every generated C++ entry and by user code, and widening it is an
/// ABI break for all of them. `<rclcpp/node.hpp>`'s `rclcpp::init` reaches this
/// through the `NROS_ENTRY_RMW` bake macro.
///
/// # Safety
/// As [`nros_cpp_init`], plus: `rmw` must be a valid NUL-terminated string or
/// NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_init_rmw(
    rmw: *const c_char,
    locator: *const c_char,
    domain_id: u8,
    node_name: *const c_char,
    namespace: *const c_char,
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { init_rmw_over(rmw, locator, domain_id, node_name, namespace, storage, None) }
}

/// [`nros_cpp_init`] for one SCHED TASK of a per-sched-task-sized image: the
/// executor is carved from `backing` (`backing_bytes`, 8-aligned) at the sizing
/// the image derived for the sched task named `sched_task`, instead of from the context's
/// inline tail (which such an image does not carry). Refused -- before a
/// session opens -- for a sched task the image sizes nothing for, or a backing below
/// the sched task's layout ([`nros_cpp_sched_task_backing_size`] says how many bytes).
///
/// # Safety
/// As [`nros_cpp_init`], plus: `sched_task` is a valid NUL-terminated string and
/// `backing` points at `backing_bytes` writable, 8-aligned bytes that outlive
/// the executor and are not otherwise accessed.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn nros_cpp_init_sched_task(
    locator: *const c_char,
    domain_id: u8,
    node_name: *const c_char,
    namespace: *const c_char,
    storage: *mut c_void,
    sched_task: *const c_char,
    backing: *mut c_void,
    backing_bytes: usize,
) -> nros_cpp_ret_t {
    let external = match unsafe { sched_task_backing(sched_task, backing, backing_bytes) } {
        Ok(b) => b,
        Err(ret) => return ret,
    };
    unsafe {
        init_rmw_over(
            core::ptr::null(),
            locator,
            domain_id,
            node_name,
            namespace,
            storage,
            Some(external),
        )
    }
}

/// [`nros_cpp_init`]
/// for the ONE executor a level runner opens per core: carved from `backing`
/// (`backing_bytes`, 8-aligned) at the image's levels sizing, every sched task's
/// (level's) members summed (`nros_node::levels_executor_sizing`). Refused
/// before a session opens on an image that sizes no sched task, or for a backing
/// below [`nros_cpp_levels_backing_size`].
///
/// # Safety
/// As [`nros_cpp_init_sched_task`], without the sched task name.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_init_levels(
    locator: *const c_char,
    domain_id: u8,
    node_name: *const c_char,
    namespace: *const c_char,
    storage: *mut c_void,
    backing: *mut c_void,
    backing_bytes: usize,
) -> nros_cpp_ret_t {
    let Some(sizing) = nros_node::levels_executor_sizing() else {
        // phase-509 P9b
        cpp_diag!(
            "nros: this image sizes no level -- the entry and the library were \
             built from different sched task tables; rebuild"
        );
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let need = sizing.u64_len() * 8;
    if backing.is_null()
        || !(backing as usize).is_multiple_of(core::mem::align_of::<u64>())
        || backing_bytes < need
    {
        cpp_diag!(
            "nros: levels executor backing refused ({backing_bytes} bytes; the levels need \
             {need}, 8-aligned)"
        );
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // SAFETY: caller contract -- `backing_bytes` writable, aligned bytes that
    // outlive the executor and nothing else touches.
    let words = unsafe {
        core::slice::from_raw_parts_mut(
            backing as *mut core::mem::MaybeUninit<u64>,
            backing_bytes / 8,
        )
    };
    unsafe {
        init_rmw_over(
            core::ptr::null(),
            locator,
            domain_id,
            node_name,
            namespace,
            storage,
            Some((words, sizing)),
        )
    }
}

/// The backing bytes [`nros_cpp_init_levels`]
/// carves, `0` on an image that sizes no level.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_levels_backing_size() -> usize {
    nros_node::levels_backing_bytes()
}

/// The backing bytes the executor of the sched task named `sched_task`
/// carves, or `0` when this image sizes no sched task of that name (its executors
/// are then the image's, carved inline).
///
/// # Safety
/// `sched_task` is NULL or a valid NUL-terminated string.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_sched_task_backing_size(sched_task: *const c_char) -> usize {
    unsafe { cstr_to_str(sched_task) }
        .and_then(nros_node::sched_task_sizing)
        .map_or(0, |s| s.u64_len() * 8)
}

/// Issue 1970 -- one sched task's own backing and the sizing it is carved at.
#[cfg(feature = "rmw-cffi")]
type SchedTaskBacking = (
    &'static mut [core::mem::MaybeUninit<u64>],
    nros_node::ExecutorSizing,
);

/// Issue 1970 -- an external backing for the sched task named `sched_task`, checked: the
/// sched task must be one the image sizes, and the backing non-null, 8-aligned and
/// at least the sched task's layout.
#[cfg(feature = "rmw-cffi")]
unsafe fn sched_task_backing(
    sched_task: *const c_char,
    backing: *mut c_void,
    backing_bytes: usize,
) -> Result<SchedTaskBacking, nros_cpp_ret_t> {
    let Some(name) = (unsafe { cstr_to_str(sched_task) }) else {
        return Err(NROS_CPP_RET_INVALID_ARGUMENT);
    };
    let Some(sizing) = nros_node::sched_task_sizing(name) else {
        // issue 1970
        cpp_diag!(
            "nros: sched task `{name}` has no executor sizing in this image -- the \
             entry and the library were built from different sched task tables; rebuild"
        );
        return Err(NROS_CPP_RET_INVALID_ARGUMENT);
    };
    let need = sizing.u64_len() * 8;
    if backing.is_null()
        || !(backing as usize).is_multiple_of(core::mem::align_of::<u64>())
        || backing_bytes < need
    {
        // issue 1970
        cpp_diag!(
            "nros: sched task `{name}`: executor backing refused ({backing_bytes} bytes; the sched task \
             needs {need}, 8-aligned)"
        );
        return Err(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    // SAFETY: caller contract -- `backing_bytes` writable, aligned bytes that
    // outlive the executor and nothing else touches.
    let words = unsafe {
        core::slice::from_raw_parts_mut(
            backing as *mut core::mem::MaybeUninit<u64>,
            backing_bytes / 8,
        )
    };
    Ok((words, sizing))
}

/// The body of [`nros_cpp_init_rmw`] and [`nros_cpp_init_sched_task`]: `external`
/// is the sched task's own backing, `None` the context's inline one.
#[cfg(feature = "rmw-cffi")]
unsafe fn init_rmw_over(
    rmw: *const c_char,
    locator: *const c_char,
    domain_id: u8,
    node_name: *const c_char,
    namespace: *const c_char,
    storage: *mut c_void,
    external: Option<SchedTaskBacking>,
) -> nros_cpp_ret_t {
    // phase-412 -- stamp the self-report BEFORE anything can reject an
    // argument. This is the first nano-ros code an image runs, so a record that
    // is still zero after this point means the image never got here at all.
    //
    // Version 1 stamped it inside the executor constructor instead. On the
    // first board run that made "never entered nano-ros" and "entered and died
    // before the executor" the same observation -- both read magic 0 -- and
    // telling them apart took a walk through the disassembly to prove the call
    // chain existed. That is the manual work the record exists to remove.
    nros_node::boot_report::init();
    // Issue 1551 — install the platform log sink before the runtime can raise
    // its first Rust-side record; no C++ board funnel does it, so without this
    // every such record was held and never printed (`nros_c`'s
    // `ensure_default_sinks` says what it cost).
    nros_c::__ensure_default_log_sinks();

    if node_name.is_null() || storage.is_null() {
        nros_node::boot_report::note_cpp_init_ret(NROS_CPP_RET_INVALID_ARGUMENT);
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    unsafe extern "C" {
        fn nros_app_register_backends();
    }
    unsafe {
        nros_app_register_backends();
    }
    // The backend registers through `nros_app_register_backends()` above —
    // generated per image, naming the backend the image bundles (RFC-0071 D11).
    // This crate names none (D9), so it makes no per-backend call of its own.
    let node_name_str = match unsafe { cstr_to_str(node_name) } {
        Some(s) => s,
        None => {
            nros_node::boot_report::note_cpp_init_ret(NROS_CPP_RET_INVALID_ARGUMENT);
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
    };

    let ns_str = if namespace.is_null() {
        "/"
    } else {
        match unsafe { cstr_to_str(namespace) } {
            Some(s) => s,
            None => {
                nros_node::boot_report::note_cpp_init_ret(NROS_CPP_RET_INVALID_ARGUMENT);
                return NROS_CPP_RET_INVALID_ARGUMENT;
            }
        }
    };

    let locator_str = if locator.is_null() {
        None
    } else {
        match unsafe { cstr_to_str(locator) } {
            Some(s) => Some(s),
            None => {
                nros_node::boot_report::note_cpp_init_ret(NROS_CPP_RET_INVALID_ARGUMENT);
                return NROS_CPP_RET_INVALID_ARGUMENT;
            }
        }
    };

    // Issue 1050 defect (3) — an EMPTY selector is "unset", not a backend named
    // "". The bake macro expands to a string literal, and a cmake variable that
    // did not resolve produces `""` rather than nothing at all; treating that
    // as a name would turn a missing bake into `Unknown backend` instead of the
    // registry default.
    let rmw_str = if rmw.is_null() {
        None
    } else {
        match unsafe { cstr_to_str(rmw) } {
            Some("") => None,
            Some(s) => Some(s),
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };

    // phase-463 W7 -- the profile switch, BEFORE the executor opens, so the
    // profile records every registration from here on. Compiled ONLY with
    // `profile-mode`: unlike the census there is no refusal arm in an image
    // without it, because Zephyr's native_sim C++ image has `env` and a refusal
    // arm is ~440 B of `.text` in it -- measured, and phase-463 W5 I3c holds an
    // RTOS image to zero bytes. Such an image writes no file, and the consumer
    // (`check-profile-against-census.py`) refuses a missing file.
    #[cfg(all(feature = "env", feature = "profile-mode"))]
    profile_arm();

    // Issue 1556 (c) -- an application census is decided BEFORE the session
    // resolves its backend, because it decides which backend that is (the
    // recorder, through the `$NROS_RMW` that `resolve_boot` reads).
    if let Err(ret) = census_arm_application(node_name_str) {
        nros_node::boot_report::note_cpp_init_ret(ret);
        return ret;
    }

    // RFC-0045 / issue 0206 — route through the ONE boot-config resolver
    // (precedence model A: hosted env > baked overlay > compiled default).
    // The header's arg/NROS_ENTRY_* chain arrives as the BAKED rung here;
    // the env rung (NROS_LOCATOR/ROS_DOMAIN_ID/NROS_NODE_NAME, hosted only)
    // and the domain validation (malformed / > DOMAIN_ID_MAX = error, never
    // silent 0) now live in nros-node, identical for Rust, C, and C++.
    // domain_id 0 = the unset sentinel (ROS convention; an explicit
    // "domain 0" and "unset" are indistinguishable at this ABI edge).
    let baked = nros_node::BootConfig {
        node_name: Some(node_name_str),
        locator: locator_str,
        // Issue 0227 — 255 (NROS_DOMAIN_ID_EXPLICIT_ZERO) = explicit domain 0;
        // 0 stays the unset sentinel; 233..=254 flow to the resolver's range
        // check and fail loudly.
        domain_id: nros_node::baked_domain_from_c_abi(domain_id),
        namespace: Some(ns_str),
        rmw: rmw_str,
    };
    // issue 0687 — see the same call in `nros-c`: the env rung is the hosted
    // edge's to supply, so the capability cfg sits at the call site.
    let config = match resolve_boot(baked) {
        Ok(cfg) => cfg,
        Err(_) => {
            nros_node::boot_report::note_cpp_init_ret(NROS_CPP_RET_INVALID_ARGUMENT);
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
    };
    // Everything above this line is argument validation; everything below is
    // the executor. A record stopping here says the inputs were rejected, and
    // `cpp_init_ret` says by which check.
    nros_node::boot_report::checkpoint(nros_node::boot_report::Stage::BootConfigResolved);
    let domain_id = config.domain_id as u8;

    // phase-271 — construct in place: carve the executor's per-entry backing from
    // the tail of the caller's `CppContext` buffer, then open the executor over
    // it and write it (offset 0) + domain_id. Heap-free; the executor's slices
    // point into the final (pinned) buffer location, so nothing is moved after.
    let ctx_ptr = storage as *mut CppContext;
    // Issue 1419 -- the inline tail at the build's sizing, except for a census
    // run, which opens at the executor's ceilings over a heap block.
    let (backing, sizing) = match external {
        Some(b) => b,
        None => match unsafe { executor_backing_for_open(ctx_ptr) } {
            Some(b) => b,
            None => {
                nros_node::boot_report::note_cpp_init_ret(NROS_CPP_RET_NOT_INIT);
                return NROS_CPP_RET_NOT_INIT;
            }
        },
    };
    // Issue 2845 -- the session goes into the context's own slot, by raw field
    // projection from `ctx_ptr` (never through a reference).
    let session_slot = nros_node::OwnedSessionSlot::as_raw(unsafe {
        core::ptr::addr_of_mut!((*ctx_ptr).session_slot)
    });
    // SAFETY: `backing` is sized/aligned for `sizing` and lives for the program
    // (caller owns the buffer, or the block is leaked); `open_in`'s contract is
    // met, and `session_slot` is a raw projection as it requires.
    match unsafe { CppExecutor::open_in_with_session_slot(&config, backing, sizing, session_slot) }
    {
        Ok(executor) => {
            // Write directly into caller-provided storage — no heap allocation.
            // Issue 1635 — the one constructor body (tag stamped last).
            unsafe { write_context(ctx_ptr, executor, domain_id as u32) };
            #[cfg(feature = "metadata-mode")]
            note_recorded_context(ctx_ptr);
            NROS_CPP_RET_OK
        }
        // Phase 155.C — surface the inner `NodeError` variant as a
        // specific `NROS_CPP_RET_*` code instead of collapsing every
        // backend failure to TRANSPORT_ERROR. Mirrors the C-side
        // `transport_error_to_ret` mapping from Phase 155.B so the
        // next `rclcpp::init -> -X` log line in the FreeRTOS / RV64
        // C++ tests identifies which precondition the backend
        // rejected.
        Err(e) => {
            let ret = node_error_to_cpp_ret(e);
            nros_node::boot_report::note_cpp_init_ret(ret);
            ret
        }
    }
}

/// Issue 0589 — the ONE way this crate emits a diagnostic.
///
/// `std::eprintln!` is FATAL on Zephyr `native_sim`. Rust std stdio goes through
/// the POSIX device-io fdtable, and fds 0/1/2 all carry
/// `stdinout_fd_op_vtable`, whose write method under
/// `CONFIG_BOARD_NATIVE_POSIX` is
///
/// ```c
/// return zvfs_write(1, buffer, count);   /* called FROM zvfs_write(1, …) */
/// ```
///
/// — unbounded self-recursion. `k_mutex` is recursive so it never deadlocks; it
/// exhausts the stack and SIGSEGVs the image (observed `lock_count = 104756`).
/// C/C++ `printf` misses this entirely because picolibc uses the console hook,
/// which is why it stayed latent until a Rust diagnostic was added to an error
/// path that actually ran (issue 0557).
///
/// So: `eprintln!` where it is safe, and the `nros_log` dispatcher on Zephyr —
/// which reaches the console when a sink is wired and is silently dropped when
/// one is not. Never fatal either way. A diagnostic that can kill the image it
/// is diagnosing is worse than no diagnostic.
// phase-359 W10 — ONE arm, through `nros_log`.
//
// There were three: `std::eprintln!` on hosted, `nros_log` on Zephyr, and — on
// no_std everywhere else — a no-op that discarded the message, because
// "no-std, non-Zephyr: nothing to write to". There is something to write to.
// `nros_log`'s default sink forwards to `nros_platform_log_write`, which the
// POSIX, FreeRTOS, ThreadX, ESP-IDF and Zephyr ports all implement, and which
// `nros-c` installs for every C/C++ image. So a FreeRTOS or ThreadX C++ image
// was throwing away exactly the diagnostics ("sched task X setup FAILED", "spin_once
// returned rc=") that explain why it is not working, on the flavours where
// they are hardest to obtain by other means.
//
// Hosted output does not move: the POSIX port's `nros_platform_log_write` writes to stderr,
// the same stream `eprintln!` used. It gains an `[ERROR] nros_cpp:` prefix,
// which no test matches against — nothing greps these lines today, and the
// harness matchers are substring checks rather than line anchors.
//
// It also retires this file's std-stdio allowlist marker (the one
// `check-no-std-stdio` reads): the reason std stdio appeared in a no_std crate
// was this macro, and it no longer appears. The marker is not written out here
// on purpose — spelling it in prose is how a gate that greps for it gets told
// a site is exempt when none is.
#[allow(unused_macros)]
macro_rules! cpp_diag {
    ($($arg:tt)+) => {{
        let logger: &'static nros_log::Logger = nros_log::get_logger("nros_cpp");
        nros_log::log_error!(logger, $($arg)+);
    }};
}

#[allow(unused_imports)]
pub(crate) use cpp_diag;

// issue 2049 — `cpp_diag!`'s sibling for status lines a healthy boot prints
// ("multi-level run — N level(s)"). Those went out at ERROR, and the boot
// record counts every ERROR (issue 1036), so each multi-level boot read as one
// with errors and its first recorded error was a status line. Same sink and
// stream, so a test matching the text is unaffected.
#[allow(unused_macros)]
macro_rules! cpp_info {
    ($($arg:tt)+) => {{
        let logger: &'static nros_log::Logger = nros_log::get_logger("nros_cpp");
        nros_log::log_info!(logger, $($arg)+);
    }};
}

#[allow(unused_imports)]
pub(crate) use cpp_info;

/// issue 0586 — map `TransportError` to the closest `NROS_CPP_RET_*` code.
///
/// The sibling of [`node_error_to_cpp_ret`], and the reason that one no longer
/// carries an inline `match` with a `_` arm. Ten call sites across
/// `publisher.rs` / `subscription.rs` / `service.rs` used to write
/// `Err(_) => NROS_CPP_RET_TRANSPORT_ERROR`, so a C++ caller was told "transport
/// error" for an unsupported operation, a bad argument, an incompatible QoS or a
/// failed allocation. `-100` is documented as the catch-all for UNMAPPED
/// variants; it should not be the answer for variants that map perfectly well.
///
/// NO wildcard, deliberately — see [`node_error_to_cpp_ret`]. Adding a
/// `TransportError` variant fails to compile here until someone decides what the
/// C++ caller should see.
///
/// `NROS_CPP_RET_TRANSPORT_ERROR` is kept for the cases that genuinely ARE the transport:
/// the connection, the peer, the wire, and a backend-specific string this layer
/// cannot interpret.
#[cfg(feature = "rmw-cffi")]
pub(crate) fn transport_error_to_cpp_ret(err: nros_rmw::TransportError) -> nros_cpp_ret_t {
    use nros_rmw::TransportError as T;
    match err {
        // Genuinely transport.
        T::ConnectionFailed | T::Disconnected | T::PublishFailed => NROS_CPP_RET_TRANSPORT_ERROR,
        T::SessionLost => NROS_CPP_RET_TRANSPORT_ERROR,
        T::KeepaliveFailed | T::PollFailed | T::JoinFailed => NROS_CPP_RET_TRANSPORT_ERROR,
        T::IncompatibleAbi | T::Backend(_) => NROS_CPP_RET_TRANSPORT_ERROR,
        // The VARIANT is gated on `nros-rmw/alloc`, and this crate's `alloc`
        // turns that on, so with `alloc` the variant always exists and the arm
        // names it. Without `alloc` the variant may or may not exist: cargo
        // unifies features across the graph, so another crate can switch on
        // `nros-rmw/alloc` alone. That case is the cfg-gated wildcard at the
        // end of this match, not an un-gated arm here. An un-gated arm was the
        // fix for that unification once (it took out the cortex-m Zephyr C++
        // leaf, `error[E0004]: non-exhaustive patterns`), and it made a
        // heap-free build fail to compile instead (issue 2115).
        #[cfg(feature = "alloc")]
        T::BackendDynamic(_) => NROS_CPP_RET_TRANSPORT_ERROR,
        // Entity creation — the C++ surface has codes for these.
        T::PublisherCreationFailed => NROS_CPP_RET_PUBLISH_FAILED,
        T::SubscriberCreationFailed => NROS_CPP_RET_SUBSCRIPTION_FAILED,
        T::ServiceServerCreationFailed | T::ServiceClientCreationFailed => {
            NROS_CPP_RET_SERVICE_FAILED
        }
        T::ServiceRequestFailed | T::ServiceReplyFailed => NROS_CPP_RET_SERVICE_FAILED,

        // Payload / capacity.
        T::SerializationError | T::DeserializationError => NROS_CPP_RET_ERROR,
        T::BufferTooSmall | T::MessageTooLarge | T::TooLarge | T::BadAlloc => NROS_CPP_RET_FULL,

        // Timing.
        T::Timeout => NROS_CPP_RET_TIMEOUT,
        T::WouldBlock | T::NoData => NROS_CPP_RET_TRY_AGAIN,

        // Caller / configuration.
        T::InvalidConfig | T::InvalidArgument => NROS_CPP_RET_INVALID_ARGUMENT,
        T::TopicNameInvalid => NROS_CPP_RET_INVALID_ARGUMENT,
        T::NodeNameNonExistent => NROS_CPP_RET_NOT_FOUND,
        T::IncompatibleQos(_) => NROS_CPP_RET_NOT_ALLOWED,
        T::Unsupported | T::LoanNotSupported => NROS_CPP_RET_UNSUPPORTED,
        T::TaskStartFailed => NROS_CPP_RET_ERROR,

        // `BackendDynamic` is gated on NROS-RMW's `alloc`, which is NOT this
        // crate's `alloc`: a cortex-m Zephyr image has the former without the
        // latter, so the variant EXISTS while the arm above is compiled out and
        // the match is non-exhaustive (E0004). Covered here, last, where a
        // wildcard belongs — an earlier attempt put it beside the arm it
        // complements, which silently shadowed every named arm after it.
        //
        // Exhaustiveness (issue 0586) still holds wherever the two gates agree;
        // this only fills the gap where they do not. `unreachable_patterns` is
        // allowed because when NEITHER crate has alloc the variant is absent and
        // this arm is genuinely dead.
        #[cfg(not(feature = "alloc"))]
        #[allow(unreachable_patterns)]
        _ => NROS_CPP_RET_TRANSPORT_ERROR,
    }
}

/// Phase 155.C — map `NodeError` to the closest `NROS_CPP_RET_*` code.
/// Unknown variants stay TRANSPORT_ERROR (-100) — the legacy catch-all.
#[cfg(feature = "rmw-cffi")]
/// phase-412 -- stable codes for the boot self-report.
///
/// EXHAUSTIVE and no `_` arm, for the reason issue 0586's gate states about the
/// ret mappers beside it: rustc must refuse a new variant until someone numbers
/// it. A `_` arm here would silently file every future error under "unknown",
/// which is the shape this whole record exists to remove.
///
/// The numbering is assigned HERE rather than taken from the Rust discriminant,
/// because a discriminant shifts when a variant is inserted and a dump decoded
/// against the wrong numbering names the wrong error, confidently. Append only.
#[cfg(feature = "rmw-cffi")]
fn node_error_class(err: &nros_node::NodeError) -> u32 {
    use nros_node::NodeError as E;
    match err {
        E::Transport(_) => 1,
        E::NameTooLong => 2,
        E::Serialization => 3,
        E::Deserialization => 4,
        E::BufferTooSmall => 5,
        E::ActionCreationFailed => 6,
        E::ServiceRequestFailed => 7,
        E::ServiceReplyFailed => 8,
        E::Timeout => 9,
        E::NotInitialized => 10,
        E::RequestInFlight => 11,
        E::NoSchedContextSlot => 12,
        E::InvalidSchedContextBinding => 13,
        E::NodeTableFull => 14,
        E::ExecutorFull => 15,
        E::BackendMismatch => 16,
        E::ShutdownCallbacksFull => 17,
        // phase-454 W10. APPENDED, per this function's own rule: the numbering
        // is assigned here and never taken from the discriminant, so a dump
        // decoded against an older table still names the right error for
        // everything below this line.
        E::DeclaredDepthMismatch => 18,
        // issue 1256. APPENDED.
        E::DeclaredQosMismatch => 19,
        // RFC-0128 D1 (phase-554 W1). APPENDED.
        E::LifecycleAlreadyRegistered => 20,
        // RFC-0128 D8 (issue 2429). APPENDED.
        E::LifecycleNodeUnnamed => 21,
        // RFC-0150 S2.R12. APPENDED.
        E::CallbackGroupSplit { .. } => 22,
        // APPENDED.
        E::InventoryRefused { .. } => 23,
        // GitHub #6877. APPENDED.
        E::NodeIdentityCollision => 24,
        // GitHub #7303. APPENDED.
        E::ExceedsTypeBound { .. } => 25,
        // GitHub #7556 follow-up. APPENDED.
        E::PlainCompanionSubscription => 26,
    }
}

/// Which `TransportError`, for the report. Append only; see [`node_error_class`].
///
/// This is the field that pays for itself: the C++ ABI collapses eight distinct
/// transport variants onto `-100`, so a board that fails to create a
/// subscription reports "transport error" and nothing says which of the eight.
#[cfg(feature = "rmw-cffi")]
fn transport_error_class(err: &nros_rmw::TransportError) -> u32 {
    use nros_rmw::TransportError as T;
    match err {
        T::ConnectionFailed => 1,
        T::Disconnected => 2,
        T::PublisherCreationFailed => 3,
        T::SubscriberCreationFailed => 4,
        T::ServiceServerCreationFailed => 5,
        T::ServiceClientCreationFailed => 6,
        T::PublishFailed => 7,
        T::ServiceRequestFailed => 8,
        T::ServiceReplyFailed => 9,
        T::SerializationError => 10,
        T::DeserializationError => 11,
        T::BufferTooSmall => 12,
        T::MessageTooLarge => 13,
        T::Timeout => 14,
        T::InvalidConfig => 15,
        T::WouldBlock => 16,
        T::TooLarge => 17,
        T::TaskStartFailed => 18,
        T::PollFailed => 19,
        T::KeepaliveFailed => 20,
        T::JoinFailed => 21,
        T::InvalidArgument => 22,
        T::Unsupported => 23,
        T::BadAlloc => 24,
        T::IncompatibleQos(_) => 25,
        T::TopicNameInvalid => 26,
        T::NodeNameNonExistent => 27,
        T::LoanNotSupported => 28,
        T::NoData => 29,
        T::IncompatibleAbi => 30,
        T::Backend(_) => 31,
        // issue 2576. APPENDED; 32 stays `BackendDynamic`'s.
        T::SessionLost => 33,
        // Gated, and covered without `alloc` by the wildcard below, for the
        // reason `transport_error_to_cpp_ret` gives (issue 2115).
        #[cfg(feature = "alloc")]
        T::BackendDynamic(_) => 32,
        // `BackendDynamic` when another crate turned on `nros-rmw/alloc`
        // without this crate's `alloc`; dead (and allowed) when neither did.
        #[cfg(not(feature = "alloc"))]
        #[allow(unreachable_patterns)]
        _ => 32,
    }
}

/// Put the error in the boot self-report, then let the caller map it.
///
/// Called from the ONE funnel every FFI failure already passes through, so a
/// path that starts returning errors tomorrow is recorded without anyone
/// remembering to add a call.
#[cfg(feature = "rmw-cffi")]
fn record_node_error(err: &nros_node::NodeError) {
    let (transport, ptr, len) = match err {
        nros_node::NodeError::Transport(t) => {
            let (ptr, len) = match t {
                // The message is a static string already in the image, so the
                // record carries where it is rather than a copy of it.
                nros_rmw::TransportError::Backend(s) => (s.as_ptr() as u32, s.len() as u32),
                _ => (0, 0),
            };
            (transport_error_class(t), ptr, len)
        }
        _ => (0, 0, 0),
    };
    nros_node::boot_report::note_error(node_error_class(err), transport, ptr, len);
}

/// Phase 155.C -- map `NodeError` to the closest `NROS_CPP_RET_*` code, and
/// record it in the boot self-report on the way past.
///
/// Gated with its two callees: without `rmw-cffi` there is no
/// `nros_rmw::TransportError` to map, and nothing in this crate calls it.
#[cfg(feature = "rmw-cffi")]
pub(crate) fn node_error_to_cpp_ret(err: nros_node::NodeError) -> nros_cpp_ret_t {
    use nros_node::NodeError as E;
    record_node_error(&err);
    // Issue 0436 — `-100` is documented as the catch-all for unmapped variants, so
    // a C++ caller sees "TransportError" for causes that are not transport at all.
    // That collapse is what made the PX4 bridge's init failure undiagnosable (the
    // #0428 class, one layer out). Name the real variant on the error path — it
    // only runs when something already failed.
    //
    // NOT on Zephyr (issue 0557 / phase-358 W5). Rust std stdio there goes
    // through the POSIX device-io fdtable, and on a `CONFIG_BOARD_NATIVE_POSIX`
    // build Zephyr's own `stdinout_write_vmeth` is
    //
    //     return zvfs_write(1, buffer, count);
    //
    // called FROM `zvfs_write(1, …)` — unbounded self-recursion, observed as a
    // `k_mutex` with `lock_count = 104756` and a SIGSEGV from stack exhaustion.
    // So this diagnostic is fatal on exactly the platform whose return code is
    // often the only thing that reaches the console. The mapping below is the
    // part that carries the information; the print is a hosted convenience.
    // issue 0589 — the `cfg` that used to sit here is GONE, and that is the fix
    // rather than a tidy-up. It suppressed this diagnostic on Zephyr because
    // `std::eprintln!` is fatal there; `cpp_diag!` now has a Zephyr arm that
    // routes through `nros_log`, so gating the CALL SITE only threw the
    // information away on the one platform whose return code is often all that
    // reaches the console. The macro picks the sink; callers do not.
    // phase-488 — the Display text too: it names the knob that sizes the table
    // (`NROS_EXECUTOR_MAX_CBS` for `ExecutorFull`), which the variant alone does not.
    crate::cpp_diag!("nros: NodeError::{err:?}: {err}");
    match err {
        E::NameTooLong => NROS_CPP_RET_INVALID_ARGUMENT,
        E::Serialization | E::Deserialization => NROS_CPP_RET_ERROR,
        E::BufferTooSmall => NROS_CPP_RET_FULL,
        E::Timeout => NROS_CPP_RET_TIMEOUT,
        E::NotInitialized => NROS_CPP_RET_NOT_INIT,
        E::RequestInFlight => NROS_CPP_RET_REENTRANT,
        E::Transport(t) => transport_error_to_cpp_ret(t),
        // issue 0557 / phase-358 W5 — these eight used to fall into the `_` arm
        // below and come out as `-100 TRANSPORT_ERROR`, which is how a Zephyr
        // Cyclone C action image reported "transport error" for a failure that
        // never touched the transport. On an embedded guest the return code is
        // frequently the ONLY thing that reaches the console (issue 0589 makes
        // the print itself fatal there), so an unmapped variant is not a cosmetic
        // problem — it is the whole diagnosis.
        E::ActionCreationFailed => NROS_CPP_RET_ERROR,
        E::ServiceRequestFailed | E::ServiceReplyFailed => NROS_CPP_RET_SERVICE_FAILED,
        E::NoSchedContextSlot => NROS_CPP_RET_FULL,
        E::InvalidSchedContextBinding => NROS_CPP_RET_INVALID_ARGUMENT,
        E::NodeTableFull | E::ExecutorFull | E::ShutdownCallbacksFull => NROS_CPP_RET_FULL,
        E::BackendMismatch => NROS_CPP_RET_UNSUPPORTED,
        // phase-454 W10 — its OWN code, for the reason `rclcpp::detail::
        // DECLARED_DEPTH_MISMATCH` gives in `rclcpp/node.hpp`: this is not a
        // backend failure, it is the image contradicting its own manifest, and
        // a code that also means "the RMW said no" would send the reader to the
        // wrong half of the tree. Same number both C++ halves already use.
        // issue 1256 — the same code for a RELIABILITY or DURABILITY
        // disagreement, for the same reason: the image contradicting its own
        // contract. The log line printed before it names which policy.
        E::DeclaredDepthMismatch | E::DeclaredQosMismatch => NROS_CPP_RET_DECLARED_DEPTH_MISMATCH,
        // RFC-0128 D1 -- the node already has a lifecycle state machine.
        E::LifecycleAlreadyRegistered => NROS_CPP_RET_ALREADY_EXISTS,
        // RFC-0128 D8 (issue 2429) -- no declared node to name the machine.
        E::LifecycleNodeUnnamed => NROS_CPP_RET_INVALID_ARGUMENT,
        // RFC-0150 S2.R12 -- a per-callback binding that would
        // split a callback group; the diagnostic above names the group.
        E::CallbackGroupSplit { .. } => NROS_CPP_RET_INVALID_ARGUMENT,
        // The image contradicting its own declared inventory: the declared-QoS
        // code, for the reason given there.
        E::InventoryRefused { .. } => NROS_CPP_RET_DECLARED_DEPTH_MISMATCH,
        // GitHub #6877 -- two nodes whose identity hashes are equal; the log
        // line before it names both. Renaming either node is the remedy.
        E::NodeIdentityCollision => NROS_CPP_RET_INVALID_ARGUMENT,
        // GitHub #7303 -- a sample over its type's stated bound.
        E::ExceedsTypeBound { .. } => NROS_CPP_RET_EXCEEDS_BOUND,
        // GitHub #7556 follow-up -- a plain subscription on a protected topic
        // the image denies (NROS-0067); the log line before it names the topic.
        E::PlainCompanionSubscription => NROS_CPP_RET_INVALID_ARGUMENT,
        // NO wildcard. Every `NodeError` variant is named above, and rustc
        // rejects a `_` arm here as unreachable — which is the property worth
        // keeping: adding a variant to `NodeError` now fails to compile until
        // someone decides what the C++ caller should see, instead of silently
        // joining the `-100` pile this arm used to be.
    }
}

/// Issue 2304 — an entity a C++ call was asked to create could not be: name it,
/// then map and record the error through [`node_error_to_cpp_ret`] (which logs
/// the variant). Its C sibling is `nros-c`'s `support::report_node_refusal`.
/// Cold: only a failure reaches it.
#[cfg(feature = "rmw-cffi")]
#[cold]
#[inline(never)]
pub(crate) fn report_entity_refusal(
    call: &str,
    what: core::fmt::Arguments<'_>,
    err: nros_node::NodeError,
) -> nros_cpp_ret_t {
    crate::cpp_diag!("{}: {} could not be created", call, what);
    node_error_to_cpp_ret(err)
}

/// Multi-RMW init for the C++ surface: opens one session per spec
/// into the CALLER'S storage, producing a real [`CppContext`].
///
/// # Why this exists next to `rclc_init_multi`
///
/// `rclc_init_multi` (the `nros-bridge` C ABI behind `<rclcpp/bridge.hpp>`'s
/// `MultiExecutor`) returns a heap `ExecutorBox { executor, _spec_strings }`. The
/// C++ Node surface casts its handle to `*mut CppContext`
/// (`{ executor, domain_id, in_dispatch, backing }`). Both begin with the SAME
/// `Executor<'static>` at offset 0, so the cast reads correctly and then writes
/// `domain_id` / `in_dispatch` over the `Vec<String>` that follows in the bridge's
/// box — memory corruption, observed as PX4 dumping core during construction.
///
/// The two surfaces need ONE handle type. This is that: same storage contract as
/// [`nros_cpp_init`] (caller owns the buffer, executor carved in place), so every
/// existing C++ path — `rclcpp::Node`, `NodeBuilder().rmw(name)`, publishers,
/// subscriptions — works against a multi-session executor unchanged.
///
/// `specs[0]` is the primary session; the rest become extras, each findable by its
/// `rmw` name (see `Executor::extra_session_ids`).
///
/// # Safety
/// `specs` must point to `specs_len` valid [`NrosCppSessionSpec`] whose string
/// fields are NUL-terminated and outlive the call; `storage` must be a
/// `NROS_CPP_EXECUTOR_STORAGE_SIZE`-byte, `u64`-aligned buffer that outlives the
/// executor (identical to `nros_cpp_init`).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_init_multi(
    specs: *const NrosCppSessionSpec,
    specs_len: usize,
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    // Issue 1551 — as in `nros_cpp_init_rmw`.
    nros_c::__ensure_default_log_sinks();
    if specs.is_null() || specs_len == 0 || storage.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    unsafe extern "C" {
        fn nros_app_register_backends();
    }
    // Same as `nros_cpp_init`: the generated strong def registers the linked
    // backends. Without this the registry is empty and every spec's lookup misses
    // (issue 0436 — `rclc_init_multi` does NOT do it, which is its own trap).
    unsafe {
        nros_app_register_backends();
    }

    // Borrow the caller's C strings for the duration of the call. `open_multi_in`
    // copies what it needs into the executor + `extra_session_ids`.
    // Fixed table — no allocator dependency (this crate is no_std-capable) and a
    // bridge names a handful of backends, not dozens.
    const MAX_SPECS: usize = 8;
    if specs_len > MAX_SPECS {
        return NROS_CPP_RET_FULL;
    }
    // Issue 2123 — every spec's properties, read into ONE pool for the call
    // (a session open keeps none of them). Twice one session's cap: a bridge
    // names two or three sessions with a few rows each, and a per-spec array
    // would put `MAX_SPECS` full tables on the caller's stack.
    const MAX_ROWS: usize = 2 * nros_node::MAX_SESSION_PROPERTIES;
    let mut pool: [(&str, &str); MAX_ROWS] = [("", ""); MAX_ROWS];
    let mut lens = [0usize; MAX_SPECS];
    let mut used = 0usize;
    for (i, len) in lens.iter_mut().take(specs_len).enumerate() {
        let spec = unsafe { &*specs.add(i) };
        // SAFETY: the caller's contract on `specs`; the two row types share
        // one layout (asserted at `nros_cpp_set_session_properties`).
        let read = unsafe {
            nros_node::lent_session_properties(
                spec.properties.cast::<nros_node::SessionProperty>(),
                spec.properties_len,
                &mut pool[used..],
            )
        };
        match read {
            Ok(n) => {
                *len = n;
                used += n;
            }
            Err(e) => {
                cpp_diag!(
                    "nros_cpp_init_multi: spec {i}'s properties: {e} (all specs together carry at \
                     most {MAX_ROWS})"
                );
                return match e {
                    nros_node::BadSessionProperties::TooMany(_) => NROS_CPP_RET_FULL,
                    nros_node::BadSessionProperties::Row(_) => NROS_CPP_RET_INVALID_ARGUMENT,
                };
            }
        }
    }
    let mut rest: &[(&str, &str)] = &pool[..used];

    let mut owned: [Option<nros_node::executor::SessionSpec<'_>>; MAX_SPECS] = Default::default();
    for (i, slot) in owned.iter_mut().take(specs_len).enumerate() {
        let spec = unsafe { &*specs.add(i) };
        let (properties, tail) = rest.split_at(lens[i]);
        rest = tail;
        let rmw = match unsafe { cstr_to_str(spec.rmw) } {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        };
        let locator = if spec.locator.is_null() {
            ""
        } else {
            match unsafe { cstr_to_str(spec.locator) } {
                Some(s) => s,
                None => return NROS_CPP_RET_INVALID_ARGUMENT,
            }
        };
        let node_name = if spec.node_name.is_null() {
            ""
        } else {
            unsafe { cstr_to_str(spec.node_name) }.unwrap_or("")
        };
        let namespace = if spec.namespace_.is_null() {
            "/"
        } else {
            unsafe { cstr_to_str(spec.namespace_) }.unwrap_or("/")
        };
        *slot = Some(nros_node::executor::SessionSpec {
            rmw,
            locator,
            domain_id: spec.domain_id,
            node_name,
            namespace,
            // Issue 2123 — the domain's own RMW file, as the caller lent it.
            properties,
        });
    }
    let mut flat: [nros_node::executor::SessionSpec<'_>; MAX_SPECS] =
        [owned[0].expect("specs_len >= 1"); MAX_SPECS];
    for (dst, slot) in flat.iter_mut().zip(owned.iter().take(specs_len)) {
        *dst = slot.expect("filled above");
    }
    let owned = &flat[..specs_len];

    let ctx_ptr = storage as *mut CppContext;
    let Some(inline_sizing) = nros_node::INLINE_SIZING else {
        // issue 1970
        cpp_diag!(
            "nros_cpp_init_multi: this image sizes its executors per sched task and \
             carries no inline executor backing"
        );
        return NROS_CPP_RET_NOT_INIT;
    };
    let backing: &'static mut [core::mem::MaybeUninit<u64>] = unsafe { inline_backing(ctx_ptr) };
    // Issue 2845 -- the session goes into the context's own slot, reached by
    // raw field projection from `ctx_ptr` (never through a reference).
    let session_slot = nros_node::OwnedSessionSlot::as_raw(unsafe {
        core::ptr::addr_of_mut!((*ctx_ptr).session_slot)
    });
    // SAFETY: as `nros_cpp_init` — caller-owned, correctly sized/aligned buffer;
    // `session_slot` as `open_multi_in_with_session_slot` requires.
    match unsafe {
        CppExecutor::open_multi_in_with_session_slot(owned, backing, inline_sizing, session_slot)
    } {
        Ok(executor) => {
            unsafe {
                write_context(
                    ctx_ptr,
                    executor,
                    owned.first().map(|s| s.domain_id).unwrap_or(0),
                )
            };
            NROS_CPP_RET_OK
        }
        Err(e) => node_error_to_cpp_ret(e),
    }
}

/// C mirror of `nros_node::executor::SessionSpec`, matching
/// `rclc_session_spec_t` in `<rclc/bridge.h>` field for field so a caller can use
/// either entry point with one struct.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
pub struct NrosCppSessionSpec {
    /// Canonical backend name, e.g. `"zenoh"`. Must be registered.
    pub rmw: *const c_char,
    /// Backend-specific locator. NULL = empty (uORB ignores it entirely).
    pub locator: *const c_char,
    /// ROS domain id.
    pub domain_id: u32,
    /// Session-default node name. NULL = empty.
    pub node_name: *const c_char,
    /// Session-default namespace. NULL = "/".
    pub namespace_: *const c_char,
    /// This session's RMW properties: its domain's RMW file,
    /// lowered on the host (`nros dev rmw session-properties` writes
    /// the table). NULL with `properties_len == 0` = none. Read during
    /// `nros_cpp_init_multi` only; the rows and their strings must outlive
    /// that call.
    pub properties: *const nros_cpp_session_property_t,
    /// Number of rows in `properties`.
    pub properties_len: usize,
}

/// Is this storage a LIVE nros context?
///
/// The one answer to "is the global session up".
///
/// It used to be `Node::GlobalStorageHolder<>::initialized`, a C++ template
/// static emitted by `node.hpp`: `rclcpp::init` set it true, `rclcpp::shutdown` set
/// it false, `nros::ok()` read it. That made the flag unreachable from C, which
/// is what blocked a pure-C `run_components` — its spin loop's EXIT CONDITION
/// is `ok()`, and C had no way to ask.
///
/// The state was also duplicated. The tag below already says whether the
/// storage holds a live `CppContext`; the C++ flag was a second answer,
/// maintained by hand at four sites, and the two could disagree — a `fini`
/// called directly (as `run_sched_tasks.c` does) tore the context down without
/// touching the flag, so `ok()` kept saying yes.
///
/// So the tag IS the flag now, and it has one owner: `nros_cpp_init*` stamps
/// it, `nros_cpp_fini` clears it, this reads it.
///
/// # Safety
/// `storage` must be NULL or point to at least `size_of::<CppContext>()` bytes
/// the caller owns. Only the leading tag word is read, and only that word is
/// trusted before the pointer is.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_context_is_live(storage: *const c_void) -> bool {
    if storage.is_null() {
        return false;
    }
    let ctx = storage as *const CppContext;
    unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) == CPP_CONTEXT_TAG }
}

/// The bytes one executor's storage occupies in THIS build:
/// `NROS_CPP_EXECUTOR_STORAGE_SIZE` from the per-build header, rounded up to
/// the 8-byte unit the storage is declared in.
///
/// It is the linked library answering, not a header: the board runners that
/// allocate or check executor storage are compiled where no nros header is in
/// reach (the NuttX seam by `build.rs` with NuttX include roots only, the
/// FreeRTOS cargo glue likewise), so a compile-time `__has_include` there fell
/// back to a literal — 81,920 on NuttX, against an 88,560-byte executor. This
/// function is the one number every runner reads instead, and it cannot
/// disagree with the object `nros_cpp_init` builds, because the same crate
/// computes both.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_executor_storage_size() -> usize {
    CPP_EXECUTOR_OPAQUE_U64S * core::mem::size_of::<u64>()
}

/// THE refusal for caller-supplied executor storage: `bytes`
/// must be at least [`nros_cpp_executor_storage_size`] and a multiple of 8
/// (it is also the STRIDE between sched task blocks, so every block after the first
/// must stay aligned), and `storage` 8-byte aligned and non-null.
///
/// Every board runner that takes executor storage from its caller (the
/// generated entry's `.bss` static) calls this before the first byte is
/// written, so a block sized from a different build's header — a stale NuttX
/// snapshot, a hand-written entry, a variant mismatch — is REFUSED with the
/// two numbers named, rather than overrun. One implementation, so the four
/// runners cannot disagree about what "big enough" means.
///
/// Returns `NROS_CPP_RET_OK`, or `NROS_CPP_RET_INVALID_ARGUMENT` after
/// logging which condition failed.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_executor_storage_check(
    storage: *const c_void,
    bytes: usize,
) -> nros_cpp_ret_t {
    let need = nros_cpp_executor_storage_size();
    let misalign = (storage as usize) % core::mem::align_of::<u64>();
    let unit = core::mem::size_of::<u64>();
    if storage.is_null() || misalign != 0 || bytes < need || !bytes.is_multiple_of(unit) {
        cpp_diag!(
            "nros: executor storage refused: {} bytes at misalignment {} (null={}); this build's \
             executor needs {} bytes in 8-byte units, 8-byte aligned — the caller sized it from \
             a different NROS_CPP_EXECUTOR_STORAGE_SIZE",
            bytes,
            misalign,
            storage.is_null(),
            need
        );
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    NROS_CPP_RET_OK
}

/// Shut down an nros executor session.
///
/// Drops the executor in-place within the caller's storage, and UNSTAMPS the
/// tag so the storage stops reading as a live context.
///
/// This used to blind-cast on the way in and leave the tag
/// stamped on the way out, and both halves were wrong.
///
/// **On the way in**: every other entry point that takes a `void*` executor
/// handle goes through `cpp_ctx_checked`, which is the fix for this — two
/// different structs travel as `void*` here, both beginning with the same
/// `Executor<'static>`, so a mixed-up handle READ correctly and then wrote this
/// struct's later fields over the other's `Vec`. That was memory corruption
/// seen as PX4 dumping core. This function was the one that skipped the check.
///
/// **On the way out**: `drop_in_place` runs the field drops and `tag: u64` has
/// none, so its bytes survived teardown. `cpp_ctx_checked` would then hand out
/// a `&mut CppContext` over a dropped executor — a use-after-free that passes
/// the very check written to prevent one. A second `nros_cpp_fini` would
/// re-close and re-drop it.
///
/// Nothing in the tree is known to have hit either, and that is not a reason to
/// leave them: the tag exists precisely so a wrong handle fails cleanly, and a
/// tag that outlives its object is worse than no tag, because it converts a
/// null-check into a confident wrong answer.
///
/// # Safety
/// `storage` must point to a live `CppContext` written by `nros_cpp_init()`, or NULL (no-op).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_fini(storage: *mut c_void) -> nros_cpp_ret_t {
    if storage.is_null() {
        return NROS_CPP_RET_OK;
    }
    // Tag-checked like every sibling. A foreign or already-finalised handle is
    // refused rather than closed — returning OK for a double-fini would make
    // the second call indistinguishable from the first.
    if unsafe { cpp_ctx_checked(storage) }.is_none() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    #[cfg(feature = "metadata-mode")]
    forget_recorded_context(storage as *mut CppContext);

    unsafe {
        let ctx = storage as *mut CppContext;
        // Issue 1635 — unhook the sink and drop the `/diagnostics` publisher
        // while the session it lives on is still open.
        (*ctx).executor.set_violation_sink(None);
        (*ctx).diag = None;
        let _ = (*ctx).executor.close();
        // phase-492 W4 — the executor lives in `c._opaque` and `executor` is
        // a reference to it, so the struct's drop glue does not reach it.
        core::ptr::drop_in_place(core::ptr::addr_of_mut!(*(*ctx).executor));
        core::ptr::drop_in_place(ctx);
        // AFTER the drop: the storage is now uninitialised memory the caller
        // still owns, and this write is what stops it reading as ours. Written
        // through the raw pointer, not a reference — there is no live
        // `CppContext` here to borrow.
        core::ptr::write(core::ptr::addr_of_mut!((*ctx).tag), 0);
    }

    NROS_CPP_RET_OK
}

/// Named variant of [`nros_board_native_run_components`].
///
/// `session_name` sets the primary session / node name visible via `ros2 node list`
/// (the #98 fix for C entries). NULL or empty → falls back to `"node"` (the
/// unified compiled default — same as the Rust `nros::main!` resolver compiled
/// default and the C++ 2-arg `rclcpp::init` default after this phase).
///
/// The generated typed C entry (`nros dev codegen entry --lang c --typed`) calls this
/// from `main`, passing `nros_boot_config_node_name(&NROS_BOOT_CONFIG)` which
/// resolves to the launch node name for single-node entries (or NULL for multi-node,
/// where the "node" default applies).
///
/// # Safety
/// `session_name` must be NULL or a valid null-terminated string.
/// `setup` must be a valid function pointer; it is invoked once with the executor
/// handle (a `*mut CppContext`) before the spin loop.
// phase-359 W10 — `env`, not `std`: this entry resolves its locator, domain
// and spin bound from the PROCESS ENVIRONMENT, which is the capability, and
// `CString` is `alloc`. Nothing here needs the flavour.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_components_named(
    session_name: *const c_char,
    setup: Option<unsafe extern "C" fn(executor: *mut c_void) -> i32>,
) -> i32 {
    // Issue 1434 — delegates with a NULL namespace, which is "this image
    // declares none" and resolves to the root. Kept as its own symbol because
    // it is the one a pre-1434 generated entry calls, and an entry TU outlives
    // the library it was generated against.
    unsafe { nros_board_native_run_components_named_ns(session_name, core::ptr::null(), setup) }
}

/// An OPTIONAL namespace argument, normalised: NULL and empty both mean "this
/// image declares none", which is `NULL` to `nros_cpp_init` and resolves to the
/// ROOT — never to the empty namespace, which would read as "configured to
/// nothing" to every rung above.
///
/// Issue 1442 — ONE spelling, shared by the two hosted C-ABI runners that take
/// the argument ([`nros_board_native_run_components_named_ns`] and
/// [`nros_board_native_run_sched_tasks_ns`]). Issue 1434 wrote this inline in the
/// first of them; a second copy in the second is exactly the drift CLAUDE.md's
/// "one shared helper rather than a second spelling" rule is about, and the
/// empty-vs-absent distinction is the part that would rot quietly.
///
/// An empty string only arises from a bake macro that did not resolve —
/// `nros_boot_config_namespace()` returns NULL when `NROS_BOOT_SET_NAMESPACE`
/// is clear — so this is the same treatment an empty `session_name` gets one
/// line up: not a node called `""`.
///
/// # Safety
/// `p` must be NULL or a valid null-terminated string.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
unsafe fn optional_cstr_arg(p: *const c_char) -> *const c_char {
    if !p.is_null() && !unsafe { core::ffi::CStr::from_ptr(p) }.is_empty() {
        p
    } else {
        core::ptr::null()
    }
}

// ---------------------------------------------------------------------------
// phase-463 W2 -- census mode: the hosted funnel IS the census producer.
//
// The generated native entry already does everything a census needs, in the
// order boot does it: register the linked backend, open the executor, seed
// every launch parameter, placement-new every component in launch order,
// register the parameter services, then spin. Census mode is that sequence
// with "write what the recorder saw and exit" where "spin" is. So the census
// binary IS the boot binary -- same target, same objects, no second compile,
// and no flag any component TU can see (phase-463 W5 I1).
//
// The switch is `$NROS_CENSUS_OUT`, read here and nowhere else. The two hosted
// runners below are `#[cfg(all(feature = "rmw-cffi", feature = "env"))]`, and
// `env` is a capability no RTOS board has (issue 0687, phase-359 W10): on the
// RTOS road this mode is not compiled out, it does not exist.
// ---------------------------------------------------------------------------

/// `$NROS_CENSUS_OUT` -- the census file a hosted run writes instead of
/// spinning. `None` when unset or empty (an empty value is "unset", the same
/// reading `optional_cstr_arg` gives an empty baked string).
///
/// phase-581 W15 — the row through its reader (RFC-0140 D11).
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
fn census_out_path() -> Option<&'static str> {
    nros_env::path(&nros_env::NROS_CENSUS_OUT)
}

// ---------------------------------------------------------------------------
// phase-463 W7 -- the PROFILE switch, `$NROS_PROFILE_OUT`.
//
// The census's sibling and the census's shape: one environment-only switch,
// read here (the hosted edge) and nowhere else, absent from every RTOS image
// because `env` is. Where the census REPLACES the spin, the profile RIDES it:
// the run transports normally and `nros::profile` times each dispatch and the
// topics it published, writing the file once a second (a killed run loses at
// most the last second). `$NROS_PROFILE_INPUTS` is the run's free-text
// `coverage.inputs` -- what the run was fed -- because RFC-0078 D1b says a
// maximum is only as good as what was exercised, and only the caller knows.
// ---------------------------------------------------------------------------

/// The hosted edge of the profile: the switch, the coverage text, the file
/// sink and the thread key `nros::profile` needs and the core does not have
/// (it is `core + alloc`). All of it through `nros::env`, the one C-library
/// edge (phase-359 W10 stage C — it was one `std` import).
#[cfg(all(feature = "rmw-cffi", feature = "env", feature = "profile-mode"))]
mod profile_edge {
    use nros::env;

    use nros_env::{self, NROS_PROFILE_INPUTS, NROS_PROFILE_OUT};

    /// The file `arm` was given. Set once, before `install`; the process
    /// environment it points into lives for the process.
    static PATH: nros_rmw::sync::Mutex<Option<&'static str>> = nros_rmw::sync::Mutex::new(None);

    /// Write-then-rename, so a reader (or a SIGTERM mid-write) never sees half.
    fn sink(doc: &str) {
        let Some(path) = PATH.with(|p| *p) else {
            return;
        };
        let tmp = alloc::format!("{path}.tmp");
        if env::write_file(&tmp, doc.as_bytes()).is_ok() {
            let _ = env::rename(&tmp, path);
        }
    }

    /// Unique per live thread.
    fn thread_key() -> usize {
        env::thread_key()
    }

    /// Arm the host profile when `$NROS_PROFILE_OUT` names a file (empty is
    /// unset; both rows read through `nros_env`, RFC-0140 D11). Idempotent: a sched-task boot opens one executor per sched task, and they
    /// share the one profile.
    pub(super) fn arm() {
        let Some(path) = nros_env::path(&NROS_PROFILE_OUT) else {
            return;
        };
        if nros::profile::enabled() {
            return;
        }
        PATH.with(|p| *p = Some(path));
        nros::profile::install(thread_key, sink);
        let launch = env::exe_name().unwrap_or_default();
        let inputs = nros_env::get(&NROS_PROFILE_INPUTS)
            .unwrap_or("live run; no replayed input set was named");
        nros::profile::enable(&launch, inputs);
    }
}

#[cfg(all(feature = "rmw-cffi", feature = "env", feature = "profile-mode"))]
use profile_edge::arm as profile_arm;

/// Point this run at the RECORDING backend, by name.
///
/// Two halves, because the registry needs both: the backend's closure has to
/// be linked (the `#[used]` anchor in `metadata_backend` keeps it, and calling
/// `nros_rmw_metadata_register` here is what makes the call site exist on a
/// path the generated `nros_app_register_backends()` stub does not cover --
/// that stub names the SHIPPING backend), and `$NROS_RMW` has to select it,
/// because `nros_cpp_init` resolves the backend through the one env reader
/// (`nros::env::rmw_selector`, issue 0687) and this funnel must not become a
/// second one. Forcing the variable rather than requiring the caller to set it
/// is what makes `NROS_CENSUS_OUT` a switch and not half of one: a census run
/// against a transporting backend would need a router to exist and would
/// record nothing.
#[cfg(all(feature = "rmw-cffi", feature = "env", feature = "metadata-mode"))]
fn census_select_backend() {
    // Issue 1419 -- NOT `let _ =`. A full registry made this fail silently,
    // and the census died one call later with "$NROS_RMW names a backend that
    // is not registered", which names the selector and not the cause. The slot
    // is reserved now (`nros-rmw-cffi`'s `recorder-slot`); if it ever is not,
    // say which registration failed.
    let ret = nros_rmw_metadata::nros_rmw_metadata_register();
    if ret != 0 {
        cpp_diag!(
            "nros census: registering the recording backend failed (rc={ret}); the RMW registry \
             holds {} slot(s) -- is the recorder's slot (`recorder-slot`) missing?",
            nros_rmw_metadata::REGISTRY_SLOTS
        );
    }
    // SAFETY: this runs in the boot funnel BEFORE the executor opens and
    // before any sched task is spawned, so the process is single-threaded at
    // this point -- the condition `set_var` asks for.
    unsafe { nros::env::set_var("NROS_RMW", nros::census_hooks::RECORDER_RMW) };
    // GitHub #6713 -- the census runs the image's own program, so the
    // executors it reports are the image's.
    nros::metadata_mode::watch_whole_program();
    // Issue 1556 (c) -- whoever selected it owns this census; the application
    // arm in `nros_cpp_init_rmw` stands down.
    CENSUS_SELECTED.store(true, core::sync::atomic::Ordering::Release);
    // Issue 1419 -- and the executor the init is about to open is sized for
    // the CODE, not for the contract. See `CENSUS_SIZING`.
    CENSUS_SIZING_PENDING.store(true, core::sync::atomic::Ordering::Release);
}

/// Issue 1419 -- the census executor's sizing, independent of the contract it
/// checks. Stated once in `nros::census_hooks` (shared with the Rust entry's
/// hosted funnel in `nros-board-linux`); see it there for why it is the
/// executor's own ceilings and not the contract's.
#[cfg(all(feature = "rmw-cffi", feature = "env", feature = "metadata-mode"))]
pub(crate) use nros::census_hooks::CENSUS_SIZING;

/// Issue 1419 -- set by `census_select_backend`, CONSUMED by the next executor
/// open (`executor_backing_for_open`). Consumed rather than sticky, so the one
/// executor a census opens is the one that is resized, and a later open in the
/// same process -- a test, or a runner that boots after a census -- gets the
/// build's sizing back.
#[cfg(all(feature = "rmw-cffi", feature = "env", feature = "metadata-mode"))]
static CENSUS_SIZING_PENDING: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// The backing and sizing `nros_cpp_init_rmw` opens its executor over: the
/// `CppContext`'s own inline tail at the build's sizing, or -- for a census
/// run only -- [`CENSUS_SIZING`] over a leaked heap block (issue 1419).
///
/// # Safety
/// `ctx_ptr` must point at caller storage of at least `sizeof(CppContext)`
/// bytes that outlives the executor, as `nros_cpp_init`'s own contract says.
#[cfg(feature = "rmw-cffi")]
unsafe fn executor_backing_for_open(ctx_ptr: *mut CppContext) -> Option<SchedTaskBacking> {
    #[cfg(all(feature = "env", feature = "metadata-mode"))]
    if CENSUS_SIZING_PENDING.swap(false, core::sync::atomic::Ordering::AcqRel) {
        let block: &'static mut [core::mem::MaybeUninit<u64>] =
            alloc::boxed::Box::leak(alloc::boxed::Box::new_uninit_slice(CENSUS_SIZING.u64_len()));
        return Some((block, CENSUS_SIZING));
    }
    // Issue 1970 -- a per-sched-task-sized image carries no inline backing.
    let Some(sizing) = nros_node::INLINE_SIZING else {
        // issue 1970
        cpp_diag!(
            "nros: this image sizes its executors per sched task and carries no \
             inline executor backing; open each sched task's executor over its own \
             (`nros_cpp_init_sched_task` / `nros_cpp_executor_open_over_session_sched_task`)"
        );
        return None;
    };
    // SAFETY: caller contract -- the inline tail is `CPP_EXECUTOR_BACKING_U64S`
    // words sized for `INLINE_SIZING` and lives as long as the buffer.
    let backing = unsafe { inline_backing(ctx_ptr) };
    Some((backing, sizing))
}

/// The first context this process opened and has not closed: the executor a
/// census or a metadata probe writes its document from. Every C++ road that
/// writes one opens exactly this one before its setup and writes before
/// `nros_cpp_fini` (a census spawns no sched task), and none of them passes
/// the handle to the writer, so it is remembered here. Null when none is open.
#[cfg(all(feature = "rmw-cffi", feature = "metadata-mode"))]
static RECORDED_CONTEXT: core::sync::atomic::AtomicPtr<CppContext> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

/// Remember `ctx` as the recorded context, unless one is already open.
#[cfg(all(feature = "rmw-cffi", feature = "metadata-mode"))]
fn note_recorded_context(ctx: *mut CppContext) {
    let _ = RECORDED_CONTEXT.compare_exchange(
        core::ptr::null_mut(),
        ctx,
        core::sync::atomic::Ordering::AcqRel,
        core::sync::atomic::Ordering::Acquire,
    );
}

/// `ctx` is closing: stop remembering it, if it is the recorded context.
#[cfg(all(feature = "rmw-cffi", feature = "metadata-mode"))]
fn forget_recorded_context(ctx: *mut CppContext) {
    let _ = RECORDED_CONTEXT.compare_exchange(
        ctx,
        core::ptr::null_mut(),
        core::sync::atomic::Ordering::AcqRel,
        core::sync::atomic::Ordering::Acquire,
    );
}

/// Before a census or probe document is written: create the endpoints the
/// first spin would create for the runtime's own use (each node's `/rosout`
/// writer, the `use_sim_time` `/clock` source) on the recorded context's
/// executor, so the document records them. Nothing when no context is open.
#[cfg(all(feature = "rmw-cffi", feature = "metadata-mode"))]
pub(crate) fn create_recorded_runtime_endpoints() {
    let ctx = RECORDED_CONTEXT.load(core::sync::atomic::Ordering::Acquire);
    // SAFETY: a non-null value is a context `init_rmw_over` stamped over
    // storage that outlives its executor, and `nros_cpp_fini` clears it before
    // that executor is dropped. The tag check and the executor lock are
    // `cpp_ctx_checked`'s: no other reference to the context is live.
    if let Some(mut ctx) = unsafe { cpp_ctx_checked(ctx.cast::<c_void>()) } {
        ctx.executor.create_runtime_endpoints();
    }
}

/// Write the census of everything the setup path declared.
///
/// Serialization is `nros_cpp_metadata_dump`'s, which is
/// `nros::metadata_mode::to_json`, which is the ONE schema emitter phase-308
/// left: an entry census and a probe sidecar are the same document with the
/// same version, so the host check reads one reader. The identity fields carry
/// the primary session's name; the CLI wraps this document with the entry's
/// provenance (RFC-0063) when it writes `build/nros/census/<entry>.json`.
///
/// Returns the process exit code: 0 when the census was written.
#[cfg(all(feature = "rmw-cffi", feature = "env", feature = "metadata-mode"))]
fn census_write(session: &core::ffi::CStr, out_path: &str) -> i32 {
    if out_path.contains('\0') {
        cpp_diag!("nros census: $NROS_CENSUS_OUT contains a NUL byte");
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Ok(session) = session.to_str() else {
        cpp_diag!("nros census: the session name is not UTF-8");
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let exe = nros::env::exe_name().unwrap_or_default();
    // Issue 2827 -- `write_metadata`, not the probe's `nros_cpp_metadata_dump`:
    // the census goes where `NROS_CENSUS_OUT` says, whatever else is set.
    let rc = crate::metadata_hooks::write_metadata(
        session,
        session,
        Some(exe.as_str()),
        Some("cpp"),
        out_path,
    );
    if rc != 0 {
        // -2 is "nothing was recorded", which for an entry census means the
        // setup path created no entity at all. Say so rather than leave a file
        // a check would read as "this image declares nothing".
        cpp_diag!("nros census: dump to `{out_path}` failed (rc={rc})");
    }
    rc
}

/// No recorder to point at: the census run refuses in [`census_write`] a
/// moment later, and the backend the image does link stays selected.
#[cfg(all(feature = "rmw-cffi", feature = "env", not(feature = "metadata-mode")))]
fn census_select_backend() {
    // Issue 1556 (c) -- a runner still owns this census (and refuses it in
    // `census_write`), so the application arm stands down here too.
    CENSUS_SELECTED.store(true, core::sync::atomic::Ordering::Release);
}

/// The census switch in an image built WITHOUT `metadata-mode`: there is no
/// recorder, so there is no census to write.
///
/// A refusal rather than a silent normal boot. The caller asked for a census
/// by naming a file; booting the image instead would leave the file absent and
/// the run looking successful, which is the shape of defect the phase exists
/// to remove.
#[cfg(all(feature = "rmw-cffi", feature = "env", not(feature = "metadata-mode")))]
fn census_write(_session: &core::ffi::CStr, out_path: &str) -> i32 {
    cpp_diag!(
        "nros census: $NROS_CENSUS_OUT=`{out_path}` but this image was built \
         without `metadata-mode` -- rebuild the NATIVE umbrella with it"
    );
    NROS_CPP_RET_UNSUPPORTED
}

/// The census switch, for the HOSTED runner that is not this
/// file's: `rclcpp::board::LinuxBoard::run_components` in `<rclcpp/detail/main.hpp>`.
///
/// That runner is header-only C++ (`rclcpp::init` into the C++ global context,
/// `setup()`, `component_spin_loop()`), and it is what every generated typed
/// SINGLE-executor C++ native entry calls. It never reached
/// [`nros_board_native_run_components_named_ns`], so `$NROS_CENSUS_OUT` was
/// read by no code on that road: a census run of the in-tree C++ workspace's
/// `linux_entry` booted normally, dialled zenoh, and exited 156 on
/// `ConnectionFailed` -- the producer an earlier fix named did not exist for the
/// entry shape the C++ workspaces generate. These two calls are that runner's
/// half of the switch, and they reuse the funnel's own three functions rather
/// than spell a second census path.
///
/// Call BEFORE `rclcpp::init`: a non-zero return means a census was asked for,
/// and the recording backend has already been selected by name (the session
/// the init then opens is the recorder's, so no router is needed). Zero means
/// a normal boot, and nothing was changed.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_census_begin() -> i32 {
    if census_out_path().is_none() {
        return 0;
    }
    census_select_backend();
    1
}

/// Write the census where `$NROS_CENSUS_OUT` names, after
/// `setup()` and INSTEAD of the spin. The second half of
/// [`nros_cpp_census_begin`]; the caller then shuts down and exits with the
/// returned code (0 when the census was written).
///
/// `session_name` is the name the runner passed to `rclcpp::init` (NULL or empty
/// is the unified default `"node"`), the same identity
/// [`nros_board_native_run_components_named_ns`] stamps its census with.
///
/// # Safety
/// `session_name` must be NULL or a valid null-terminated string.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_census_finish(session_name: *const c_char) -> i32 {
    let Some(path) = census_out_path() else {
        // `begin` said no census, or the environment changed between the two
        // calls. Either way there is nothing to write, and a SUCCESS here would
        // let a runner that skipped `begin`'s answer exit 0 with no file.
        cpp_diag!("nros census: finish called with no $NROS_CENSUS_OUT set");
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name: &core::ffi::CStr = if session_name.is_null() {
        c"node"
    } else {
        // SAFETY: caller contract -- a valid NUL-terminated string.
        let s = unsafe { core::ffi::CStr::from_ptr(session_name) };
        if s.is_empty() { c"node" } else { s }
    };
    census_write(name, path)
}

/// Install the hosted termination guard, and have a parked spin return on it.
fn install_termination_guard() -> usize {
    // GitHub #6832 -- the signal posts the wake object; only this tells the
    // executor that the wake was for the loop around the spin. GitHub #7020 --
    // the executor (and its spin) exists only with an RMW, which is nros-node's
    // `has_rmw` and nros-cpp's `rmw-cffi`; without one there is no spin to stop,
    // and the guard below is all a signal needs.
    #[cfg(feature = "rmw-cffi")]
    nros_node::executor::set_spin_stop_query(nros_platform::termination::requested);
    nros_platform::termination::install_guard()
}

/// Install the hosted termination guard for a C++ runner whose
/// loop lives in a header (`rclcpp::board::LinuxBoard::run_components` in
/// `<rclcpp/detail/main.hpp>`). The Rust runners in this file call
/// `nros_platform::termination` directly; this is the same call, under a C
/// name a header can reach — not a second guard.
///
/// Call BEFORE `rclcpp::init`, so a signal that arrives during `setup` is not
/// lost. Returns how many of SIGTERM / SIGINT now carry the guard (0 where the
/// application already handles both, or off POSIX). Idempotent.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_termination_guard_install() -> i32 {
    install_termination_guard() as i32
}

/// `true` once a guarded SIGTERM / SIGINT has arrived. `nros::ok()`
/// folds it in, which is `rclcpp::ok()`'s contract: a signal makes the spin
/// loops return, and the runner's `rclcpp::shutdown()` then closes the session.
/// Always `false` where no guard was installed.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_termination_requested() -> bool {
    nros_platform::termination::requested()
}

// ---------------------------------------------------------------------------
// Issue 1556 (c) -- the census switch for a C++ APPLICATION that owns its own
// `main` and its own loop (`nros_app_main` + `rclcpp::init*` + `rclcpp::spin_once`
// / `wait_for_service` / `call`), the C++ sibling of `nros-c`'s `census.rs`.
//
// The two runners above answer `$NROS_CENSUS_OUT` where the BOARD owns the
// boot: they select the recorder before `rclcpp::init`, run `setup`, and write
// instead of spinning. A standalone application has no such runner, so the
// switch rides the two calls every such program makes, in the order it makes
// them -- the C half's shape, on this crate's own funnel:
//
// 1. `nros_cpp_init_rmw` ARMS it (`census_arm_application`), before the
//    session resolves its backend: the same `census_select_backend` the
//    runners call, so the recorder is selected by name and the executor opens
//    at `CENSUS_SIZING`. Skipped when a runner has already selected it -- the
//    runner owns that census and writes it after `setup`.
// 2. The first BLOCKING call writes the census and exits
//    (`census_finish_application_if_armed`): an application declares, then
//    blocks, and its first block is where everything it creates up front has
//    been created. `nros_cpp_spin_once` (which `spin_for`, `spin` and every
//    `Future::wait` loop on), the service client's `wait_for_service` and
//    blocking `call`, and the action client's `wait_for_action_server`,
//    `send_goal` and `get_result`.
//
// Hosted only, like every census path: `env` is a capability no RTOS board
// has, and without it both calls are empty.
// ---------------------------------------------------------------------------

/// Set by `census_select_backend`: a census has been selected for this process
/// by SOMEONE -- a runner, or the application arm below. Sticky, so the arm in
/// `nros_cpp_init_rmw` never takes over a runner's census.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
static CENSUS_SELECTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The application census armed by `nros_cpp_init_rmw`: the session name it
/// opened with, written into the census as the identity a runner would stamp.
/// `Some` iff armed.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
static APPLICATION_CENSUS: nros_rmw::sync::Mutex<Option<alloc::ffi::CString>> =
    nros_rmw::sync::Mutex::new(None);

/// Issue 1556 (c) -- arm an APPLICATION census at `nros_cpp_init_rmw`.
///
/// `Ok(())` means "carry on": no census was asked for, a runner owns it, or the
/// recorder is now selected and the first blocking call will write it. An image
/// without the recorder REFUSES (non-zero from `rclcpp::init`, no file) rather
/// than booting normally and dialling a router -- `nros-c`'s rule.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
fn census_arm_application(session: &str) -> Result<(), nros_cpp_ret_t> {
    if CENSUS_SELECTED.load(core::sync::atomic::Ordering::Acquire) {
        return Ok(());
    }
    let Some(path) = census_out_path() else {
        return Ok(());
    };
    if !cfg!(feature = "metadata-mode") {
        cpp_diag!(
            "nros census: $NROS_CENSUS_OUT=`{path}` but this C++ image was built without \
             `metadata-mode` -- there is no recorder to dump"
        );
        return Err(NROS_CPP_RET_UNSUPPORTED);
    }
    census_select_backend();
    let name = alloc::ffi::CString::new(if session.is_empty() { "node" } else { session })
        .unwrap_or_else(|_| alloc::ffi::CString::from(c"node"));
    APPLICATION_CENSUS.with(|armed| *armed = Some(name));
    Ok(())
}

#[cfg(all(feature = "rmw-cffi", not(feature = "env")))]
fn census_arm_application(_session: &str) -> Result<(), nros_cpp_ret_t> {
    Ok(())
}

/// Issue 1556 (c) -- at the head of every blocking entry point: if
/// `nros_cpp_init_rmw` armed an application census, write it and exit the
/// process instead of blocking. Returns only when none is armed (always, on a
/// build without `env`).
#[cfg(feature = "rmw-cffi")]
pub(crate) fn census_finish_application_if_armed() {
    #[cfg(feature = "env")]
    {
        let armed = APPLICATION_CENSUS.with(Option::take);
        let Some(name) = armed else {
            return;
        };
        let code = match census_out_path() {
            Some(path) => census_write(&name, path),
            None => {
                cpp_diag!("nros census: armed at init, but $NROS_CENSUS_OUT is gone");
                NROS_CPP_RET_INVALID_ARGUMENT
            }
        };
        nros::env::exit(code);
    }
}

/// [`nros_board_native_run_components_named`] with the primary
/// session's NAMESPACE.
///
/// `node_namespace` is the launch-declared namespace the generated entry reads
/// out of `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or
/// empty means the image declares none, which resolves to the root — NOT to the
/// empty namespace. It is the BAKED rung of the boot-config precedence ladder, and
/// this is the HOSTED runner, so `$NROS_NODE_NAMESPACE` still outranks it
/// (`nros_cpp_init` → `try_resolve_hosted` reads
/// `env.namespace.or(baked.namespace)`).
///
/// Additive rather than a third parameter on the symbol above, for the reason
/// `nros_cpp_init_rmw` is additive over `nros_cpp_init`: the older
/// spelling is what every already-generated entry TU calls.
///
/// # Safety
/// As [`nros_board_native_run_components_named`], plus: `node_namespace` must
/// be NULL or a valid null-terminated string.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_components_named_ns(
    session_name: *const c_char,
    node_namespace: *const c_char,
    setup: Option<unsafe extern "C" fn(executor: *mut c_void) -> i32>,
) -> i32 {
    // Issue 1597 — kept for an entry TU generated before
    // `nros_board_native_run_components_named_in` existed (issue 1050's rule),
    // as `nros_board_rtos_run_components_ns` is kept (issue 1568): one block
    // at the linked library's own size, handed to the runner.
    let stride = nros_cpp_executor_storage_size();
    let mut storage: alloc::vec::Vec<u64> = alloc::vec![0u64; stride / core::mem::size_of::<u64>()];
    unsafe {
        nros_board_native_run_components_named_in(
            core::ptr::null(),
            0, // nothing stated: the resolver's env and default rungs speak
            session_name,
            node_namespace,
            setup,
            storage.as_mut_ptr().cast(),
            stride,
        )
    }
}

/// Issue 2714 — the locator a host runner hands `nros_cpp_init` as the BAKED
/// rung: the image's stated `locator` (`NROS_ENTRY_LOCATOR`, which
/// `<rclc/detail/entry_config.h>` defaults to `""`), with `""` meaning "not
/// stated", exactly as `<rclc/detail/baked_rmw.h>` reads the same macro.
/// NULL leaves the rung empty, so `$NROS_LOCATOR` and then the backend's own
/// default speak, and the boot report attributes the value truthfully.
///
/// # Safety
/// `p` is NULL or a NUL-terminated string.
unsafe fn stated_locator(p: *const c_char) -> *const c_char {
    if p.is_null() || unsafe { *p } == 0 {
        core::ptr::null()
    } else {
        p
    }
}

/// Issue 2714 — a host runner's `(locator, domain_id)` ARE the image's
/// statement (`NROS_ENTRY_LOCATOR`, `NROS_ENTRY_DOMAIN_ID_C_ABI`), decoded as
/// `nros_cpp_init` will decode them, so the environment overriding either is
/// reported by the same rule the `linux` board uses
/// (`nros::env::warn_env_overrides_statement`).
///
/// # Safety
/// `locator` is NULL or a NUL-terminated string.
#[cfg(feature = "env")]
unsafe fn warn_env_overrides_stated(locator: *const c_char, domain_id: u8) {
    unsafe { warn_env_overrides_stated_identity(locator, domain_id, core::ptr::null()) }
}

// RFC-0140 D9, phase-581 W12.
/// [`warn_env_overrides_stated`], plus the image's stated backend: `rmw` is
/// `NROS_ENTRY_RMW`. NULL or empty is "not stated", so the environment setting
/// it warns nothing. The node name and namespace are not compared here: their
/// rule depends on the node count and warns where each node is created
/// (`nros_node::executor::env_identity`, issue 2739).
///
/// # Safety
/// Each pointer is NULL or a NUL-terminated string.
#[cfg(feature = "env")]
unsafe fn warn_env_overrides_stated_identity(
    locator: *const c_char,
    domain_id: u8,
    rmw: *const c_char,
) {
    let text = |p: *const c_char| -> Option<&str> {
        if p.is_null() {
            return None;
        }
        unsafe { core::ffi::CStr::from_ptr(p) }
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
    };
    ::nros::env::warn_env_overrides_statement(&::nros::BootConfig {
        locator: text(unsafe { stated_locator(locator) }),
        domain_id: nros_node::baked_domain_from_c_abi(domain_id),
        rmw: text(rmw),
        ..Default::default()
    });
}

/// [`warn_env_overrides_stated`] for a C++ host entry that opens its session
/// through `rclcpp::init_in` rather than a runner (`main.hpp`'s native
/// `run_components`): the same statement, the same rule, the same warning.
///
/// # Safety
/// `locator` is NULL or a NUL-terminated string.
#[cfg(feature = "env")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_warn_env_overrides_stated(locator: *const c_char, domain_id: u8) {
    unsafe { warn_env_overrides_stated(locator, domain_id) }
}

/// [`nros_cpp_warn_env_overrides_stated`] with the image's stated backend
/// beside the connect facts: `rmw` (`NROS_ENTRY_RMW`). NULL or empty is "not
/// stated". `$NROS_RMW` and `$NROS_SESSION_MODE` warn once where they
/// override a stated value, as `$ROS_DOMAIN_ID` does.
///
/// # Safety
/// Each pointer is NULL or a NUL-terminated string.
#[cfg(feature = "env")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_warn_env_overrides_stated_identity(
    locator: *const c_char,
    domain_id: u8,
    rmw: *const c_char,
) {
    unsafe { warn_env_overrides_stated_identity(locator, domain_id, rmw) }
}

/// [`nros_board_native_run_components_named_ns`] over
/// CALLER-SUPPLIED executor storage: the host twin of
/// `nros_board_rtos_run_components_in`, and the runner a
/// generated native single-executor C entry calls.
///
/// `executor_storage` is `storage_bytes` bytes, 8-byte aligned — the entry's
/// file-scope `__nros_executor_storage`, sized from the per-build
/// `NROS_CPP_EXECUTOR_STORAGE_SIZE` (the C twin of the C++ entry's
/// `Node::GlobalStorageHolder<0>::storage`). The linked library refuses a
/// short, misaligned or null block before a byte is written. Before this the
/// `CppContext` was a `MaybeUninit` on the caller's stack.
///
/// # Safety
/// As [`nros_board_native_run_components_named_ns`], plus: `executor_storage`
/// must be valid for writes of `storage_bytes` bytes for the duration of the
/// call and used by nothing else meanwhile.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_components_named_in(
    locator: *const c_char,
    domain_id: u8,
    session_name: *const c_char,
    node_namespace: *const c_char,
    setup: Option<unsafe extern "C" fn(executor: *mut c_void) -> i32>,
    executor_storage: *mut c_void,
    storage_bytes: usize,
) -> i32 {
    unsafe {
        nros_board_native_run_components_stated_in(
            locator,
            domain_id,
            core::ptr::null(),
            session_name,
            node_namespace,
            setup,
            executor_storage,
            storage_bytes,
        )
    }
}

/// [`nros_board_native_run_components_named_in`] with the image's STATED
/// backend (`rmw`, the entry's `NROS_ENTRY_RMW`; NULL or empty = not stated)
/// beside its other statements, so `$NROS_RMW` overriding it warns as the other
/// identity rows do. The selector the session
/// opens with is unchanged: `rmw` is compared, never selected.
///
/// A C entry reaches this through `<rclc/detail/main.h>`, which maps the
/// `_named_in` call onto it when the entry was built with `NROS_ENTRY_RMW`.
///
/// # Safety
/// As [`nros_board_native_run_components_named_in`], plus: `rmw` must be NULL
/// or a NUL-terminated string.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn nros_board_native_run_components_stated_in(
    locator: *const c_char,
    domain_id: u8,
    rmw: *const c_char,
    session_name: *const c_char,
    node_namespace: *const c_char,
    setup: Option<unsafe extern "C" fn(executor: *mut c_void) -> i32>,
    executor_storage: *mut c_void,
    storage_bytes: usize,
) -> i32 {
    let setup = match setup {
        Some(f) => f,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    // The one refusal every runner shares (issue 1568).
    let chk = nros_cpp_executor_storage_check(executor_storage, storage_bytes);
    if chk != NROS_CPP_RET_OK {
        return chk;
    }

    // Resolve session name: null / empty → "node" (unified default, phase 266).
    let name_resolved: &core::ffi::CStr = if session_name.is_null() {
        c"node"
    } else {
        let s = unsafe { core::ffi::CStr::from_ptr(session_name) };
        if s.is_empty() { c"node" } else { s }
    };

    // issue 0687 — this entry USED to read `$NROS_LOCATOR` / `$ROS_DOMAIN_ID`
    // here and pass them down as the BAKED rung. `nros_cpp_init` already
    // applies the env rung through `try_resolve_hosted`, so the overlay was a
    // second reader of the same two variables — and it disagreed with the
    // first: it did not see the (since retired) legacy locator alias, and turned a malformed or out-of-range
    // `$ROS_DOMAIN_ID` into a SILENT domain 0, which is the failure mode #206
    // fixed for every other language. Passing NULL/0 (the unset sentinels)
    // hands the whole question to the one resolver.
    // Issue 1434 — an EMPTY namespace is "unset", not the empty namespace, for
    // the same reason an empty `session_name` above is not a node called "".
    // Issue 1442 moved the test into `optional_cstr_arg` when the sched-task runner
    // needed the same one.
    let ns_resolved: *const c_char = unsafe { optional_cstr_arg(node_namespace) };

    // phase-463 W2 -- census mode, decided BEFORE the session opens because it
    // decides which backend opens it. See the region above `optional_cstr_arg`.
    let census = census_out_path();
    if census.is_some() {
        census_select_backend();
    }

    // Issue 1732 — a SIGTERM / SIGINT ends the spin below instead of the
    // process, so `nros_cpp_fini` closes the session on the way out. Before
    // the session opens, so a signal during `setup` is not lost. The shared
    // spelling (`nros_platform::termination`) the Rust board uses too.
    install_termination_guard();

    let sptr = executor_storage;
    // Issue 2714 -- the environment wins over the stated values, and says so;
    // RFC-0140 D9 -- the stated backend too.
    unsafe { warn_env_overrides_stated_identity(locator, domain_id, rmw) };
    let rc = unsafe {
        nros_cpp_init(
            stated_locator(locator),
            domain_id,
            name_resolved.as_ptr(),
            ns_resolved,
            sptr,
        )
    };
    if rc != NROS_CPP_RET_OK {
        return rc as i32;
    }

    let setup_rc = unsafe { setup(sptr) };

    // phase-463 W2 -- "dump and exit 0" exactly where "spin" is. Everything a
    // census counts has been declared by now: setup constructed and configured
    // every component in launch order, on the parameters this entry seeded.
    //
    // Issue 1419 -- written EVEN WHEN setup failed, with the failure still the
    // exit code. The census executor is not sized from the contract it checks
    // (`CENSUS_SIZING`), so what still stops setup here is code that boots at
    // no sizing -- a constructor's own error, more callbacks than the
    // executor's masks can name (`CALLBACK_SLOT_CAPACITY`).
    // Discarding the file left the cross configure reading "census missing"
    // (a warning); kept, the CLI marks it incomplete and every check against
    // it refuses.
    if let Some(path) = census {
        let rc = census_write(name_resolved, path);
        unsafe { nros_cpp_fini(sptr) };
        return if setup_rc != 0 { setup_rc } else { rc };
    }

    if setup_rc != 0 {
        unsafe { nros_cpp_fini(sptr) };
        return setup_rc;
    }

    // Issue 0329 — the bounded (`NROS_ENTRY_SPIN_MS`) external-observer path is
    // the shared wall-clock budgeted spin; reuse `nros_cpp_spin_for` instead of a
    // second hand-rolled budget loop. Unbounded, a native entry runs until the
    // process is signalled, so a plain `spin_once` loop suffices (no per-tick
    // yield — native is preemptively scheduled).
    let bound_ms: u32 = entry_spin_ms().min(u32::MAX as u64) as u32;
    // phase-521 W6 — the executor's own answer, not a fixed 10 ms. A
    // termination posts the executor's wake object (POSIX guard), so a long
    // park still ends on SIGTERM.
    let ret = if bound_ms != 0 {
        let budget_ms = unsafe { nros_cpp_entry_spin_budget_ms(sptr) };
        unsafe { nros_cpp_spin_for(sptr, bound_ms, budget_ms) as i32 }
    } else {
        loop {
            // Issue 1732 — the guard's flag ends the unbounded run cleanly.
            if nros_platform::termination::requested() {
                break 0;
            }
            // Asked each turn: a session's readiness can change once its
            // transport connects.
            let budget_ms = unsafe { nros_cpp_entry_spin_budget_ms(sptr) };
            let last = unsafe { nros_cpp_spin_once(sptr, budget_ms) };
            if last != NROS_CPP_RET_OK {
                break last as i32;
            }
        }
    };

    if nros_platform::termination::requested() {
        nros_log::log_info!(
            nros_log::get_logger("nros_cpp"),
            "nros: termination signal received; closing the RMW session"
        );
    }
    unsafe { nros_cpp_fini(sptr) };
    ret
}

/// Typed C Entry lifecycle (unnamed variant).
///
/// Delegates to [`nros_board_native_run_components_named`] with a NULL session
/// name, which resolves to the unified default `"node"`.
/// Kept for ABI back-compatibility with callers that do not pass a
/// name; new generated entries call `nros_board_native_run_components_named`
/// directly with the baked boot-config node name.
///
/// # Safety
/// `setup` must be a valid function pointer.
// phase-359 W10 — `env`, not `std`: this entry resolves its locator, domain
// and spin bound from the PROCESS ENVIRONMENT, which is the capability, and
// `CString` is `alloc`. Nothing here needs the flavour.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_components(
    setup: Option<unsafe extern "C" fn(executor: *mut c_void) -> i32>,
) -> i32 {
    unsafe { nros_board_native_run_components_named(core::ptr::null(), setup) }
}

// ============================================================================
// Node
// ============================================================================

/// Opaque node handle.
///
/// A node is a lightweight view into the executor: it borrows the
/// executor for its lifetime. The C++ FFI stores the executor pointer
/// plus the node name/namespace and re-creates the borrow when needed.
#[repr(C)]
pub struct nros_cpp_node_t {
    /// Pointer to the parent executor handle (not owned).
    pub executor: *mut c_void,
    /// Node name (null-terminated, max 64 bytes including null).
    pub name: [u8; NROS_CPP_NAME_LEN],
    /// Node namespace (null-terminated, max 64 bytes including null).
    pub namespace: [u8; NROS_CPP_NAMESPACE_LEN],
    /// Opaque NodeId returned by
    /// `Executor::node_builder(...).build()`. `0` = primary Node
    /// (legacy single-Session creation path); non-zero values route
    /// publisher / subscription / service creation through the
    /// per-Node session resolved via
    /// `Executor::node_session_mut(NodeId)`.
    /// The executor `NodeId`, stored BIASED BY ONE: `0` means "no
    /// node registered", `n` means `NodeId(n - 1)`.
    ///
    /// The bias exists because `NodeId` is an INDEX and the executor's node
    /// table starts empty, so the first node a C/C++ entry creates is
    /// `NodeId(0)` — indistinguishable from the "unset" sentinel this field used
    /// to carry. Every `node_id != 0` check then treated a single-node entry's
    /// only node as absent. Use [`store_node_id`] / [`node_id_opt`]; never read
    /// this field raw.
    pub node_id: u8,
    /// Reserved for future use; pad to next u64 boundary.
    pub _reserved: [u8; NROS_CPP_NODE_RESERVED],

    // Phase 211.H (issue 0052) — per-topic QoS overrides the deploy plan lowered
    // from `qos_overrides.<topic>.<role>.<policy>` launch params. Set by
    // `nros_cpp_node_set_qos_overrides`; folded into each entity's QoS at
    // publisher/subscription create time. Appended at the END so existing field
    // offsets (the C++ ABI) are unchanged; null/0 = no overrides (legacy).
    /// Pointer to a `&'static`-lifetime array of [`nros_cpp_qos_override_t`], or
    /// null. The generated/hand-written entry owns the storage for the node's
    /// lifetime.
    pub qos_overrides: *const nros_cpp_qos_override_t,
    /// Number of entries in `qos_overrides`. 0 = none.
    pub qos_overrides_len: usize,
}

/// One per-topic QoS override, the C++-FFI mirror of
/// Rust's `nros_rmw::QoSOverride` (and nros-c's `rclc_qos_override_t`). The
/// deploy plan lowers a `qos_overrides.<topic>.<role>.<policy>` launch param
/// into a `&'static` array of these, which the entry installs on the node via
/// [`nros_cpp_node_set_qos_overrides`]; the node folds matching `(topic, role)`
/// entries into each entity's QoS at create time, before the backend-compat
/// check. Plain scalar fields only (no `#[repr(C)]` enums) → trivially stable
/// cbindgen output.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_qos_override_t {
    /// Resolved (remapped) topic, NUL-terminated UTF-8 (e.g. `"/chatter"`).
    pub topic: *const c_char,
    /// `0` = publisher, `1` = subscription.
    pub role: u8,
    /// `0` = reliability, `1` = durability, `2` = history, `3` = depth,
    /// `4` = deadline, `5` = lifespan, `6` = liveliness,
    /// `7` = liveliness_lease_duration. Append-only — these numbers are baked
    /// into shipped images; `nros_rmw::qos_override_policy` is the SSoT.
    pub policy: u8,
    /// Policy-specific value: reliability `0`=best_effort/`1`=reliable;
    /// durability `0`=volatile/`1`=transient_local; history
    /// `0`=keep_last/`1`=keep_all; depth = the KeepLast depth; deadline /
    /// lifespan / liveliness_lease_duration = milliseconds; liveliness =
    /// the `QoSLivelinessPolicy` discriminant
    /// (`0`=none/`1`=automatic/`2`=manual_by_topic/`3`=manual_by_node).
    pub value: u32,
}

// GitHub #7789 -- this row crosses the Rust component install seam as
// `nros_rmw::QoSOverrideRow`, which sits below this crate and cannot name it.
// One layout: the same size, alignment, field offsets and field types.
const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    use nros_rmw::QoSOverrideRow as Row;
    assert!(size_of::<nros_cpp_qos_override_t>() == size_of::<Row>());
    assert!(align_of::<nros_cpp_qos_override_t>() == align_of::<Row>());
    assert!(offset_of!(nros_cpp_qos_override_t, topic) == offset_of!(Row, topic));
    assert!(offset_of!(nros_cpp_qos_override_t, role) == offset_of!(Row, role));
    assert!(offset_of!(nros_cpp_qos_override_t, policy) == offset_of!(Row, policy));
    assert!(offset_of!(nros_cpp_qos_override_t, value) == offset_of!(Row, value));
};
// The field TYPES, by construction: this compiles only while every field of
// one row moves into the same-named field of the other unchanged.
#[allow(dead_code)]
const fn qos_override_row_fields_agree(r: nros_cpp_qos_override_t) -> nros_rmw::QoSOverrideRow {
    nros_rmw::QoSOverrideRow {
        topic: r.topic,
        role: r.role,
        policy: r.policy,
        value: r.value,
    }
}

pub(crate) const NROS_CPP_QOS_OVERRIDE_ROLE_PUBLISHER: u8 = 0;
pub(crate) const NROS_CPP_QOS_OVERRIDE_ROLE_SUBSCRIPTION: u8 = 1;

/// Phase 305 W3 (issue 0255) — resolve an entity source name (`~`/relative
/// expansion + launch remap rules) against the identity carried by the C
/// node handle, via the executor-side remap table. Every nros-cpp entity
/// registration funnels its topic/service/action name through this before
/// it reaches the wire.
#[cfg(feature = "rmw-cffi")]
pub(crate) fn resolve_node_entity_name(
    ctx: &CppContext,
    node_ref: &nros_cpp_node_t,
    source: &str,
) -> Result<nros_node::names::ResolvedName, ()> {
    let name = core::str::from_utf8(&node_ref.name)
        .ok()
        .and_then(|s| s.split('\0').next())
        .unwrap_or("");
    let ns = core::str::from_utf8(&node_ref.namespace)
        .ok()
        .and_then(|s| s.split('\0').next())
        .unwrap_or("/");
    ctx.executor.resolve_entity_name_for(name, ns, source)
}

/// Fold any overrides matching `(topic, role)` into `qos`. Mirrors
/// `nros_rmw::QoSProfile::apply_overrides`: single linear scan,
/// last-write-wins, no alloc. `overrides` may be null (`len == 0` ⇒ no-op).
///
/// # Safety
/// `overrides` must be null or point to `len` valid `nros_cpp_qos_override_t`,
/// each `topic` null or a valid NUL-terminated UTF-8 C string for the call.
pub(crate) unsafe fn apply_qos_overrides(
    mut qos: nros_rmw::QoSProfile,
    overrides: *const nros_cpp_qos_override_t,
    len: usize,
    topic: &str,
    role: u8,
) -> nros_rmw::QoSProfile {
    if overrides.is_null() || len == 0 {
        return qos;
    }
    let table = unsafe { core::slice::from_raw_parts(overrides, len) };
    for ovr in table {
        if ovr.role != role || ovr.topic.is_null() {
            continue;
        }
        let Ok(ovr_topic) = (unsafe { core::ffi::CStr::from_ptr(ovr.topic) }).to_str() else {
            continue;
        };
        if ovr_topic != topic {
            continue;
        }
        // Issue 0303 — ONE decoder lives in `nros-rmw`. This match used to be
        // spelled here with a silent catch-all, so a policy added to the enum
        // reached three languages and not this one.
        if let Some(value) = nros_rmw::decode_qos_override_value(ovr.policy, ovr.value) {
            qos.apply_override_value(value);
        }
    }
    qos
}

// issue 0052
/// Install the per-topic QoS override table on `node`. Every entity
/// created afterwards folds the matching `(topic, role)` entries into its QoS —
/// the C++ mirror of Rust's `NodeHandle::set_qos_overrides`. `overrides` must
/// outlive the node. `len == 0` (or null) clears.
///
/// # Safety
/// `node` must point to an initialised `nros_cpp_node_t`; `overrides` null or
/// `len` valid entries living at least as long as the node.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_qos_overrides(
    node: *mut nros_cpp_node_t,
    overrides: *const nros_cpp_qos_override_t,
    len: usize,
) -> nros_cpp_ret_t {
    let Some(node) = (unsafe { node.as_mut() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    node.qos_overrides = overrides;
    node.qos_overrides_len = len;
    NROS_CPP_RET_OK
}

/// Maximum RMW backend name length for `nros_cpp_node_options_t`.
/// Mirrors `BACKEND_NAME_MAX` in `nros-rmw-cffi`.
pub const NROS_CPP_RMW_NAME_LEN: usize = 32;

/// Maximum per-Node locator override length for `nros_cpp_node_options_t`.
pub const NROS_CPP_LOCATOR_LEN: usize = 128;

/// Maximum namespace length for `nros_cpp_node_options_t`. Matches the
/// inline buffer in `nros_cpp_node_t`.
pub const NROS_CPP_NAMESPACE_LEN: usize = 64;

/// Maximum node name length for the inline buffer in `nros_cpp_node_t`. Phase
/// 192.5 — single source for what was an inlined `64` at every name-buffer site.
/// NOTE: `nros_node::limits` uses a larger namespace/name bound; this C++ ABI is
/// the deliberately-fixed 64-byte embedded inline — reconcile in a follow-up if
/// they are required to match (changing it is a `#[repr(C)]` ABI change).
pub const NROS_CPP_NAME_LEN: usize = 64;

/// Reserved padding bytes in `nros_cpp_node_t` (pad `node_id` to the next u64
/// boundary). Names the struct-layout `7`.
pub const NROS_CPP_NODE_RESERVED: usize = 7;

/// Sentinel value for `domain_id_override`. When set, the executor's
/// existing domain_id is used.
pub const NROS_CPP_DOMAIN_ID_INHERIT: u32 = u32::MAX;

/// Extended node-creation options (C++ FFI).
///
/// Mirrors `rcl_node_options_t` in nros-c — same field
/// shape, separate FFI surface so the two language wrappers can evolve
/// independently. Used by `nros_cpp_node_create_ex` and the C++
/// `NodeBuilder` wrapper in `rclcpp/node.hpp`.
#[repr(C)]
pub struct nros_cpp_node_options_t {
    /// Namespace storage (UTF-8, NUL-terminated within `namespace_len`).
    pub namespace: [u8; NROS_CPP_NAMESPACE_LEN],
    /// Length of `namespace` in bytes (excluding NUL).
    pub namespace_len: usize,
    /// RMW backend name (e.g. "zenoh", "cyclonedds"). Empty selects first-registered.
    pub rmw_name: [u8; NROS_CPP_RMW_NAME_LEN],
    /// Length of `rmw_name`.
    pub rmw_name_len: usize,
    /// Optional per-Node locator override. Empty inherits the executor's.
    pub locator: [u8; NROS_CPP_LOCATOR_LEN],
    /// Length of `locator`.
    pub locator_len: usize,
    /// Per-Node domain ID. `NROS_CPP_DOMAIN_ID_INHERIT` = inherit.
    pub domain_id_override: u32,
    /// SchedContext slot to bind on handles created via this Node.
    /// 0 = executor default.
    pub sched_context_id: u8,
    /// Reserved for future use; must be zero.
    pub _reserved: [u8; 3],
}

impl Default for nros_cpp_node_options_t {
    fn default() -> Self {
        Self {
            namespace: [0u8; NROS_CPP_NAMESPACE_LEN],
            namespace_len: 0,
            rmw_name: [0u8; NROS_CPP_RMW_NAME_LEN],
            rmw_name_len: 0,
            locator: [0u8; NROS_CPP_LOCATOR_LEN],
            locator_len: 0,
            domain_id_override: NROS_CPP_DOMAIN_ID_INHERIT,
            sched_context_id: 0,
            _reserved: [0u8; 3],
        }
    }
}

/// Zero-initialised `nros_cpp_node_options_t`.
///
/// All length fields default to 0 ("inherit"); `domain_id_override` is
/// `NROS_CPP_DOMAIN_ID_INHERIT`. The C++ `NodeOptions` wrapper consumes
/// this via `Executor::node_builder(name)`.
///
/// "inherit" is the vocabulary of the WHOLE struct, namespace
/// included: `rmw_name_len == 0` inherits the executor's backend,
/// `locator_len == 0` its locator, `domain_id_override ==
/// NROS_CPP_DOMAIN_ID_INHERIT` its domain, and `namespace_len == 0` its
/// namespace. To place a node at the ROOT of a namespaced executor, WRITE the
/// root: `namespace_ = "/"`, `namespace_len = 1`.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_node_get_default_options() -> nros_cpp_node_options_t {
    nros_cpp_node_options_t::default()
}

/// Issue 1473 — copy the namespace the executor RECORDED for `node_id` into a
/// handle's inline buffer, normalising the empty spelling to the root.
///
/// ONE site, called by both `nros_cpp_node_create` and
/// `nros_cpp_node_create_ex`, because the handle and the `NodeRecord` giving
/// two answers is the defect this closes — not merely the two entry points
/// giving two answers to each other.
///
/// Before this, each entry point wrote its own ARGUMENT back into the handle
/// (`"/"` when the caller named nothing) while `NodeBuilder::build()` resolved
/// something else into the record. That split was live and not theoretical: a
/// C++ publisher, subscription or service takes its namespace from the HANDLE
/// (`resolve_node_entity_name`), while an action takes it from the RECORD
/// (`nros_node::executor::action` resolves `(name, namespace)` out of
/// `self.nodes[id]`) — so one node could publish at `/` and serve its actions
/// under `/island`.
///
/// `MEASURED` (2026-09-25, stub backend, executor at `/island`): `_ex` with
/// `namespace_len == 0` recorded `/island` and reported `/`.
/// Issue 2739 — the handle's NAME is the one the record holds, which the
/// environment may have overridden (`NROS_NODE_NAME`, RFC-0140 D9), the rule
/// [`store_recorded_namespace`] applies to the namespace. `requested` is the
/// fallback when the record cannot be read.
#[cfg(feature = "rmw-cffi")]
fn store_recorded_name(
    executor: &CppExecutor,
    node_id: nros_node::executor::NodeId,
    requested: &str,
    out: &mut nros_cpp_node_t,
) {
    out.name = [0u8; NROS_CPP_NAME_LEN];
    let name = executor
        .node(node_id)
        .map_or(requested, |r| r.name.as_str());
    let n = core::cmp::min(name.len(), NROS_CPP_NAME_LEN - 1);
    out.name[..n].copy_from_slice(&name.as_bytes()[..n]);
}

#[cfg(feature = "rmw-cffi")]
fn store_recorded_namespace(
    executor: &CppExecutor,
    node_id: nros_node::executor::NodeId,
    out: &mut nros_cpp_node_t,
) {
    out.namespace = [0u8; NROS_CPP_NAMESPACE_LEN];
    let recorded = executor.node(node_id).map(|r| r.namespace.as_str());
    // An executor that recorded nothing is the root; so is one that recorded
    // the empty string, which `nros_node::names` already normalises that way
    // (`an_empty_namespace_normalises_to_root`). The handle carries ONE
    // spelling of the root so `get_namespace()` never hands a caller `""`.
    let ns = match recorded {
        Some(s) if !s.is_empty() => s,
        _ => "/",
    };
    let n = core::cmp::min(ns.len(), NROS_CPP_NAMESPACE_LEN - 1);
    out.namespace[..n].copy_from_slice(&ns.as_bytes()[..n]);
}

/// Issue 1473 — the NUL-terminated namespace a handle carries, as a `&str`.
///
/// The counterpart read of [`store_recorded_namespace`]: both node-create
/// paths report the handle's namespace to the metadata recorder, and one
/// spelling of "decode the inline buffer" is one place for the `"/"` fallback
/// to live.
#[cfg(feature = "rmw-cffi")]
fn handle_namespace(node: &nros_cpp_node_t) -> &str {
    core::str::from_utf8(&node.namespace)
        .ok()
        .and_then(|s| s.split('\0').next())
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
}

/// Create a node on an executor.
///
/// Equivalent to populating an [`nros_cpp_node_options_t`] with the
/// supplied namespace + zero defaults and calling
/// `nros_cpp_node_create_ex`. Kept for source compatibility with
/// older callers.
///
/// # Parameters
/// * `executor_handle` — Opaque executor handle from `nros_cpp_init()`.
/// * `name` — Node name (null-terminated). Must not be NULL.
/// * `namespace` — Node namespace (null-terminated). **NULL or `""` is
///   UNSET**: the node INHERITS the executor's namespace, exactly as
///   `nros_cpp_node_create_ex` does for `namespace_len == 0`. Pass `"/"` to
///   place the node at the ROOT explicitly — the two are different requests
///   and this ABI keeps them apart.
/// * `out_node` — Receives the node handle on success.
///
/// # Safety
/// * `executor_handle` must be a valid handle from `nros_cpp_init()`.
/// * `name` must be a valid null-terminated string.
/// * `namespace` must be a valid null-terminated string or NULL.
/// * `out_node` must be a valid pointer to an `nros_cpp_node_t`.
///
/// # Returns
/// `NROS_CPP_RET_OK` on success, error code otherwise.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_create(
    executor_handle: *mut c_void,
    name: *const c_char,
    namespace: *const c_char,
    out_node: *mut nros_cpp_node_t,
) -> nros_cpp_ret_t {
    if name.is_null() || out_node.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) if !s.is_empty() && s.len() < 64 => s,
        _ => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    // Issue 1473 — `None` is "the caller named no namespace", which is what
    // `NodeBuilder` was already built to answer (`build()` falls back to the
    // executor's namespace when `.namespace()` was never called). This used to
    // substitute the literal `"/"` here and then ALWAYS call `.namespace()`,
    // so an unset namespace OVERRODE the executor's with the root while
    // `nros_cpp_node_create_ex` — the function this one is documented as a
    // shorthand for — inherited it. `""` is unset too: an empty C string
    // cannot be told apart from "the caller filled nothing in", which is the
    // rule `rclcpp::init`'s `node_namespace` and `NodeHandle::resolve_namespace`
    // already state, and it is the 4-arg spelling of `namespace_len == 0`.
    let ns_arg = if namespace.is_null() {
        None
    } else {
        match unsafe { cstr_to_str(namespace) } {
            Some(s) if s.len() < NROS_CPP_NAMESPACE_LEN => {
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            }
            _ => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };

    // Phase 268 (RFC-0046) — register the node through `Executor::node_builder`
    // (the one shared site both languages funnel through) so it gets a distinct
    // NodeId + NodeRecord carrying this name. Previously this left `node_id = 0`
    // (unregistered), so node-id-keyed entity paths — notably the raw arena
    // subscription register — fell back to the session's name. A multi-node
    // entry therefore collapsed every such entity onto the single session name
    // (`/node`) instead of its component (`/talker`, `/listener`). With a real
    // NodeId, `node_session_mut(node_id)` still resolves the shared primary
    // session (no rmw override → slot 0), so routing is unchanged — only the
    // node identity is now correct per component, matching the Rust + `_ex`
    // paths.
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor_handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let mut builder = ctx.executor.node_builder(name_str);
    if let Some(ns) = ns_arg {
        builder = builder.namespace(ns);
    }
    let node_id = match builder.build() {
        Ok(id) => id,
        // Issue 2304 -- say which node and why, not a bare ERROR.
        Err(e) => {
            return report_entity_refusal(
                "nros_cpp_node_create",
                format_args!("node {}", name_str),
                e,
            );
        }
    };

    let out = unsafe { &mut *out_node };
    out.executor = executor_handle;
    store_recorded_name(ctx.executor, node_id, name_str, out);
    // Issue 1473 — the RESOLVED namespace, read back from the record the
    // builder just wrote, never the argument. See `store_recorded_namespace`.
    store_recorded_namespace(ctx.executor, node_id, out);
    store_node_id(out, node_id);
    out._reserved = [0u8; NROS_CPP_NODE_RESERVED];
    // Every field of an OUT parameter is written here: a caller may hand in
    // uninitialised storage (a `MaybeUninit`, or C stack), and
    // `nros_cpp_subscription_create` / `_publisher_create` READ these two. Left
    // unwritten, a census run dereferenced stack garbage as the override table
    // and died with SIGSEGV in `apply_qos_overrides`.
    // `nros_cpp_node_set_qos_overrides` sets them afterwards.
    out.qos_overrides = core::ptr::null();
    out.qos_overrides_len = 0;

    // phase-308 — open this node in the metadata recorder so the entities
    // declared next attribute to it (the RMW seam carries no node). No-op
    // unless `metadata-mode` is on. Reads the namespace back out of the handle
    // for the same reason the `_ex` path does: the recorder must see the
    // namespace the node LANDED in, not the one the caller asked for.
    // Under `ACTIVE`: reading the namespace back is work an empty hook body
    // does not remove (phase-463 W5 I4).
    if nros::census_hooks::ACTIVE {
        let ns_str = handle_namespace(out);
        nros::census_hooks::on_node_create(name_str, ns_str, ctx.domain_id);
    }

    NROS_CPP_RET_OK
}

/// Issue 0312 — the ROS 2 type-hash spelling used when a caller supplies none.
///
/// Upstream uses `RIHS01_<hex>` (Iron+) or the literal `TypeHashNotSupported`
/// (Humble). An EMPTY string is neither, and it is what most in-tree C examples
/// and the user-facing templates pass. That mattered invisibly: the field is a
/// SEGMENT of the ROS 2 liveliness keyexpr, so an empty hash produced a token
/// `rmw_zenoh_cpp` does not count — the entity delivered data normally while
/// being absent from `ros2 topic info` / `ros2 node info`. Delivery does not use
/// the hash, so nothing failed loudly.
///
/// Normalising here rather than rejecting keeps every existing caller working
/// AND discoverable; a caller that knows its hash should still pass it, since
/// the sentinel means "unknown", not "any".
pub(crate) const TYPE_HASH_UNSPECIFIED: &str = "TypeHashNotSupported";

/// Issue 0312 — map an empty type hash to [`TYPE_HASH_UNSPECIFIED`].
pub(crate) fn normalize_type_hash(hash: &str) -> &str {
    if hash.is_empty() {
        TYPE_HASH_UNSPECIFIED
    } else {
        hash
    }
}

/// Issue 0312 — encode an executor node index into the handle field, biased by
/// one so `0` can keep meaning "unset". Pure `u8` (not `NodeId`) so it holds
/// without the `rmw-cffi` feature and stays unit-testable.
pub(crate) const fn encode_node_id(raw: u8) -> u8 {
    raw.saturating_add(1)
}

/// Issue 0312 — decode the handle field. `None` when no node is registered.
pub(crate) const fn decode_node_id(field: u8) -> Option<u8> {
    if field == 0 { None } else { Some(field - 1) }
}

/// Store an executor [`NodeId`] on a handle.
#[cfg(feature = "rmw-cffi")]
pub(crate) fn store_node_id(out: &mut nros_cpp_node_t, id: nros_node::executor::NodeId) {
    out.node_id = encode_node_id(id.raw());
}

/// phase-476 W0 — hand a freshly registered entry's handle to the C++ caller,
/// recording `node` as its owner first, so `nros_cpp_node_destroy` releases it.
///
/// Used by every registration whose C++ handle is a COPYABLE two-word value
/// (dispatch subscriptions, service servers and clients, timers). Not by the
/// action paths: their C++ object is the unique holder and releases its own
/// entry by slot, so a node-scoped release there would let that later
/// self-release reach the slot's next occupant.
#[cfg(feature = "rmw-cffi")]
pub(crate) fn issue_owned_handle(
    executor: &mut nros_node::Executor,
    node: &nros_cpp_node_t,
    handle_id: nros_node::executor::HandleId,
    out_handle_id: *mut usize,
) {
    if let Some(node_id) = node_id_opt(node) {
        executor.set_entry_owner(handle_id, node_id);
    }
    // SAFETY: every caller checked `out_handle_id` for null on entry.
    unsafe {
        *out_handle_id = handle_id.to_raw();
    }
}

/// Issue 0312 — decode [`nros_cpp_node_t::node_id`]. `None` when the handle
/// carries no registered node (zero-initialised by a caller that never called
/// `nros_cpp_node_create*`).
///
/// Before the bias, this was spelled `if node.node_id != 0` at eight call sites,
/// and a single-node entry's `NodeId(0)` read as "no node" at every one of them.
/// The visible symptom was a listener that received fine yet advertised no
/// subscription to ROS 2 discovery: the arena registration fell back to the
/// executor's own (empty) node name, so `create_subscription` skipped the
/// liveliness token that `ros2 topic info` counts.
#[cfg(feature = "rmw-cffi")]
pub(crate) fn node_id_opt(node: &nros_cpp_node_t) -> Option<nros_node::executor::NodeId> {
    decode_node_id(node.node_id).map(nros_node::executor::NodeId::from_raw)
}

/// Create a node with extended options.
///
/// Thin C++ FFI wrapper over the Rust `Executor::node_builder(name)
/// .rmw(...).locator(...).domain_id(...).namespace(...).sched(...)
/// .build()` chain. The `options.rmw_name` selector binds the Node to
/// a registered RMW backend; subsequent handle creations on the Node
/// route through that backend's session.
///
/// Currently the per-Node SchedContext field and the multi-Session
/// `extra_sessions` plumbing land via a follow-up
/// once the C++ executor surfaces `Executor::node_builder` directly.
/// The options struct round-trips into `nros_cpp_node_t` storage today
/// so users can write code against the final API surface.
///
/// # Parameters
/// * `executor_handle` — Opaque executor handle.
/// * `name` — Node name (null-terminated). Must not be NULL.
/// * `options` — Pointer to a populated `nros_cpp_node_options_t`. NULL
///   is rejected; use `nros_cpp_node_get_default_options()` to get a
///   zero-initialised instance. **`namespace_len == 0` is UNSET**: the node
///   INHERITS the executor's namespace, the same answer
///   `nros_cpp_node_create` gives for a NULL or empty `namespace`. Write
///   `namespace_ = "/"`, `namespace_len = 1` to place the node at the ROOT
///   explicitly.
/// * `out_node` — Receives the node handle on success.
///
/// # Safety
/// All pointer arguments must satisfy their per-parameter rules. The
/// options struct's length fields must not overrun their buffers.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_create_ex(
    executor_handle: *mut c_void,
    name: *const c_char,
    options: *const nros_cpp_node_options_t,
    out_node: *mut nros_cpp_node_t,
) -> nros_cpp_ret_t {
    if executor_handle.is_null() || name.is_null() || options.is_null() || out_node.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    if name_str.is_empty() || name_str.len() >= 64 {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    let opts = unsafe { &*options };
    if opts.namespace_len > NROS_CPP_NAMESPACE_LEN
        || opts.rmw_name_len > NROS_CPP_RMW_NAME_LEN
        || opts.locator_len > NROS_CPP_LOCATOR_LEN
    {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    // Phase 104.C.9.b — drive Rust's `Executor::node_builder(name)
    // .rmw(...).locator(...).domain_id(...).namespace(...).sched(...).
    // build()` and store the returned NodeId on the C++ node handle.
    // Subsequent `nros_cpp_publisher_create` / `_subscription_create`
    // / `_service_*_create` calls observe `node_id != 0` and route
    // through `Executor::node_session_mut(NodeId)` instead of the
    // primary session.
    // Issue 0436 — VALIDATE the handle. This is the site where a `MultiExecutor` /
    // `rclc_init_multi` handle used to be cast to `CppContext`: both start with the
    // same `Executor`, so the cast read fine and the later field writes corrupted
    // the other struct's `Vec` (PX4 dumped core). Now it is a clean error.
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor_handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let mut builder = ctx.executor.node_builder(name_str);
    if opts.rmw_name_len > 0 {
        let rmw = unsafe { core::str::from_utf8_unchecked(&opts.rmw_name[..opts.rmw_name_len]) };
        builder = builder.rmw(rmw);
    }
    if opts.locator_len > 0 {
        let loc = unsafe { core::str::from_utf8_unchecked(&opts.locator[..opts.locator_len]) };
        builder = builder.locator(loc);
    }
    if opts.domain_id_override != NROS_CPP_DOMAIN_ID_INHERIT {
        builder = builder.domain_id(opts.domain_id_override);
    }
    if opts.namespace_len > 0 {
        let ns = unsafe { core::str::from_utf8_unchecked(&opts.namespace[..opts.namespace_len]) };
        builder = builder.namespace(ns);
    }
    if opts.sched_context_id != 0 {
        builder = builder.sched(nros_node::executor::sched_context::SchedContextId(
            opts.sched_context_id,
        ));
    }
    let node_id = match builder.build() {
        Ok(id) => id,
        // Issue 2304 -- say which node and why, not a bare ERROR.
        Err(e) => {
            return report_entity_refusal(
                "nros_cpp_node_create_ex",
                format_args!("node {}", name_str),
                e,
            );
        }
    };

    let out = unsafe { &mut *out_node };
    out.executor = executor_handle;
    store_recorded_name(ctx.executor, node_id, name_str, out);

    // Issue 1473 — the RESOLVED namespace, read back from the record the
    // builder just wrote. This used to write the OPTIONS back (`"/"` when the
    // caller filled nothing in), which threw away the inheritance the
    // `.namespace()` call above had deliberately not overridden: the executor
    // recorded `/island` and the handle — which every C++ publisher,
    // subscription and service reads its namespace from — said `/`.
    store_recorded_namespace(ctx.executor, node_id, out);
    store_node_id(out, node_id);
    out._reserved = [0u8; NROS_CPP_NODE_RESERVED];
    // Every field of an OUT parameter is written here: a caller may hand in
    // uninitialised storage (a `MaybeUninit`, or C stack), and
    // `nros_cpp_subscription_create` / `_publisher_create` READ these two. Left
    // unwritten, a census run dereferenced stack garbage as the override table
    // and died with SIGSEGV in `apply_qos_overrides`.
    // `nros_cpp_node_set_qos_overrides` sets them afterwards.
    out.qos_overrides = core::ptr::null();
    out.qos_overrides_len = 0;

    // phase-308 — open this node in the metadata recorder so the entities
    // declared next attribute to it (the RMW seam carries no node). Read out
    // of the handle just written rather than re-derived, so the recorder sees
    // the namespace the node LANDED in. No-op unless `metadata-mode` is on.
    // Under `ACTIVE`: reading the namespace back is work an empty hook body
    // does not remove (phase-463 W5 I4).
    if nros::census_hooks::ACTIVE {
        let ns_str = handle_namespace(out);
        nros::census_hooks::on_node_create(name_str, ns_str, ctx.domain_id);
    }

    NROS_CPP_RET_OK
}

/// Destroy a node: release the arena entries it registered through a copyable
/// handle. The node record itself stays in the executor's node table.
///
/// # Safety
/// `node` must be NULL or a handle `nros_cpp_node_create*` filled. Its
/// `executor` may point at storage `nros_cpp_fini` has already finalised; only
/// that storage's tag is read in that case.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_destroy(node: *mut nros_cpp_node_t) -> nros_cpp_ret_t {
    // phase-476 W0 — release every arena entry this node registered through a
    // copyable handle (`issue_owned_handle`). A C++ callback's capture is
    // copied into the arena and usually holds the node's `this`, so an entry
    // that outlived the node would dispatch into freed memory. A node whose
    // executor was already finalised has nothing to release:
    // `cpp_ctx_checked` reads the tag `nros_cpp_fini` clears.
    #[cfg(feature = "rmw-cffi")]
    if !node.is_null() {
        // SAFETY: a non-null `node` is a handle `nros_cpp_node_create*` filled.
        let node_ref = unsafe { &*node };
        if let (Some(node_id), Some(mut ctx)) = (node_id_opt(node_ref), unsafe {
            cpp_ctx_checked(node_ref.executor)
        }) {
            // SAFETY: every handle the C++ side holds for these entries is
            // checked by generation on use, so none reaches a later occupant.
            unsafe { ctx.executor.release_node(node_id) };
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    let _ = node;
    NROS_CPP_RET_OK
}

/// Get the node name.
///
/// Returns a pointer to the null-terminated name string stored in the node handle.
/// The pointer is valid as long as the `nros_cpp_node_t` is alive.
///
/// # Safety
/// `node` must be a valid pointer to an initialized `nros_cpp_node_t`, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_name(node: *const nros_cpp_node_t) -> *const c_char {
    if node.is_null() {
        return core::ptr::null();
    }
    unsafe { (*node).name.as_ptr() as *const c_char }
}

/// Get the node namespace.
///
/// Returns a pointer to the null-terminated namespace string stored in the node handle.
/// The pointer is valid as long as the `nros_cpp_node_t` is alive.
///
/// This is the RESOLVED namespace, the one the executor recorded
/// for this node, never the argument the caller passed. A node created with an
/// unset namespace on an executor opened at `/island` answers `/island`, which
/// is also where its relative topics resolve; one created with an explicit
/// `"/"` answers `/`. The two used to be indistinguishable here.
///
/// # Safety
/// `node` must be a valid pointer to an initialized `nros_cpp_node_t`, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_namespace(
    node: *const nros_cpp_node_t,
) -> *const c_char {
    if node.is_null() {
        return core::ptr::null();
    }
    unsafe { (*node).namespace.as_ptr() as *const c_char }
}

/// This node's fully-qualified name — `rclcpp::Node::get_fully_qualified_name`.
///
/// Writes `<namespace>/<name>` into `buf`, null-terminated, collapsing the root
/// namespace. `out_len` receives the length written, or on `NROS_CPP_RET_FULL`
/// the length that WOULD be written; it may be NULL.
///
/// The join itself is `nros_node::names::fully_qualified_name`, the one
/// implementation this and the C API and the Rust `Node` all reach.
///
/// # Safety
/// `node` must be valid; `buf` must be writable for `buf_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_fully_qualified_name(
    node: *const nros_cpp_node_t,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> nros_cpp_ret_t {
    if node.is_null() || buf.is_null() || buf_len == 0 {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let node = unsafe { &*node };
    let (Ok(name), Ok(ns)) = (unsafe {
        (
            core::ffi::CStr::from_ptr(node.name.as_ptr() as *const c_char).to_str(),
            core::ffi::CStr::from_ptr(node.namespace.as_ptr() as *const c_char).to_str(),
        )
    }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Ok(fqn) = nros_node::names::fully_qualified_name(name, ns) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let bytes = fqn.as_bytes();
    if !out_len.is_null() {
        unsafe { *out_len = bytes.len() };
    }
    if bytes.len() + 1 > buf_len {
        return NROS_CPP_RET_FULL;
    }
    unsafe {
        // `c_char` is `u8` on ARM/aarch64 and `i8` on x86 — `.cast::<u8>()` is
        // the repo idiom for the pair (see `nros-c/src/node.rs`), because an
        // `as` cast here is a no-op clippy rejects on one arch and required on
        // the other.
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), bytes.len());
        *buf.cast::<u8>().add(bytes.len()) = 0;
    }
    NROS_CPP_RET_OK
}

/// The serialization format the backend behind
/// THIS node speaks, as its cross-image identity string (`"cdr"`, `"uorb"`).
///
/// Resolved through `Executor::node_session_mut(node_id)`, i.e. the same
/// session a publisher created on this node would be built against. A node
/// created by `nros_cpp_node_create_ex` naming `rmw = "xrce"` sits on its own
/// session in the executor's table, so an image with two such nodes gets two
/// answers from this one function — which is the case a compile-time constant
/// (`nros_node::IMAGE_SERIALIZATION_FORMAT`, the generated
/// `NROS_SERIALIZATION_FORMAT` macro) cannot describe at all.
///
/// Returns a static, null-terminated string the caller must not free, or NULL
/// if `node` is NULL, its executor handle is not an nros-cpp context, its
/// session cannot be resolved, or the backend does not declare a format. NULL
/// is not a synonym for `"cdr"`.
///
/// # Safety
/// `node` must be a valid pointer to an initialized `nros_cpp_node_t`, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_serialization_format(
    node: *const nros_cpp_node_t,
) -> *const c_char {
    if node.is_null() {
        return core::ptr::null();
    }

    #[cfg(feature = "rmw-cffi")]
    {
        let node = unsafe { &*node };
        let Some(mut ctx) = (unsafe { cpp_ctx_checked(node.executor) }) else {
            return core::ptr::null();
        };
        // No NodeId (a node handle built before registration, or one whose
        // record is gone) means no per-node session to ask, and the primary
        // session is a GUESS in exactly the image this function exists for.
        let Some(node_id) = node_id_opt(node) else {
            return core::ptr::null();
        };
        match ctx.executor.node_session_mut(node_id) {
            Some(session) => session.serialization_format_cstr(),
            None => core::ptr::null(),
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        core::ptr::null()
    }
}

/// The RMW backend behind THIS node, by name — ROS 2's
/// `rmw_get_implementation_identifier()`, asked per node.
///
/// Resolved through `Executor::node_session_mut(node_id)`, exactly as
/// [`nros_cpp_node_get_serialization_format`]: a node created with an explicit
/// `rmw` sits on its own session, so an image linking two backends gets two
/// answers. The nano-ros backend name (`"zenoh"`, `"cyclonedds"`, `"xrce"`,
/// `"uorb"`), never a stock `rmw_*_cpp` name; a backend that states none
/// answers the name it was registered under.
///
/// Returns a static, null-terminated string the caller must not free, or NULL
/// if `node` is NULL, its executor handle is not an nros-cpp context, or its
/// session cannot be resolved.
///
/// # Safety
/// `node` must be a valid pointer to an initialized `nros_cpp_node_t`, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_rmw_implementation_identifier(
    node: *const nros_cpp_node_t,
) -> *const c_char {
    if node.is_null() {
        return core::ptr::null();
    }

    #[cfg(feature = "rmw-cffi")]
    {
        let node = unsafe { &*node };
        let Some(mut ctx) = (unsafe { cpp_ctx_checked(node.executor) }) else {
            return core::ptr::null();
        };
        // No NodeId (a node handle built before registration, or one whose
        // record is gone) means no per-node session to ask, and the primary
        // session is a GUESS in exactly the image this function exists for.
        let Some(node_id) = node_id_opt(node) else {
            return core::ptr::null();
        };
        match ctx.executor.node_session_mut(node_id) {
            Some(session) => session.implementation_identifier_cstr(),
            None => core::ptr::null(),
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        core::ptr::null()
    }
}

/// Return the `nros_log::Logger` keyed on this node's
/// name. Opaque handle on the C++ side; pass to `NROS_LOG_*` macros.
///
/// # Safety
/// `node` must be a valid pointer to an initialized `nros_cpp_node_t`,
/// or NULL (in which case NULL is returned).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_logger(
    node: *const nros_cpp_node_t,
) -> *const core::ffi::c_void {
    if node.is_null() {
        return core::ptr::null();
    }
    let name_ptr = unsafe { (*node).name.as_ptr() };
    // Find the NUL terminator in the fixed-size `name` array to
    // build a `&str` for the intern table lookup.
    let name_bytes = unsafe { core::slice::from_raw_parts(name_ptr, (*node).name.len()) };
    let nul = name_bytes.iter().position(|&b| b == 0).unwrap_or(0);
    let name = core::str::from_utf8(&name_bytes[..nul]).unwrap_or("");
    // phase-427 W5 — `resolve_logger`, not `get_logger`. `rclcpp::Node::
    // get_logger()` reaches this; the lookup-only form answered the catch-all
    // `DEFAULT_LOGGER` for every node name nobody registered, so two nodes in
    // one image emitted under one name and the accessor could not say which
    // node wrote a record. That is the sentinel W5 replaced, by another route.
    let logger: &'static nros_log::Logger = nros_log::resolve_node_logger(name);
    (logger as *const nros_log::Logger).cast()
}

/// phase-427 W5 — the runtime half, on the accessor `rclcpp::Node::get_logger()`
/// actually calls.
///
/// `one_node_type.cpp`'s `two_nodes_two_logger_names()` is a COMPILE probe: it
/// pins the return type and that the name comes off the node, which a lookup
/// against the catch-all logger also satisfies. What it cannot see is the name
/// a dispatched `Record` carries, and before this the two disagreed —
/// `nros_log::get_logger` answers `DEFAULT_LOGGER` for any name no `'static`
/// Logger was registered under, so every node in a C++ image emitted under
/// `"nros"`.
///
/// The nodes here are `nros_cpp_node_t` values built by hand rather than by
/// `nros_cpp_node_create`, because the accessor reads exactly one field — the
/// name — and node creation needs a live executor and a backend session. The
/// full node-lifecycle form of this claim is
/// `nros_node::executor::tests::two_nodes_on_one_executor_emit_under_their_own_names`.
#[cfg(test)]
mod node_logger_name_tests {
    use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

    use super::*;

    /// Capture, `no_std`: this crate has neither `alloc` nor `std` under a
    /// workspace build, so the sink records the (pointer, length) of each
    /// record's logger name instead of copying it.
    ///
    /// Sound because these names are `&'static`: `Logger::name` is a
    /// `&'static str`, and one created by `nros_log::resolve_logger` points
    /// into nros-log's static name arena, which has no free list.
    const SLOTS: usize = 8;
    static SEEN_PTR: [AtomicPtr<u8>; SLOTS] =
        [const { AtomicPtr::new(core::ptr::null_mut()) }; SLOTS];
    static SEEN_LEN: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
    static SEEN_N: AtomicUsize = AtomicUsize::new(0);

    /// Every record this test emits carries it, and the sink keeps nothing
    /// else. The sink is process-global, so under `cargo test` it also sees
    /// what OTHER tests log while it is installed, and `nros_log::init`
    /// replays the records sibling tests raised before any sink existed (the
    /// early ring) — counting those made this test 6 records over 2 whenever
    /// it was not first in its process (issue 1999).
    const MARKER: &str = "w5 cpp marker";

    struct NameCapturingSink;
    impl nros_log::LogSink for NameCapturingSink {
        fn log(&self, record: &nros_log::Record<'_>) {
            if record.message != MARKER {
                return;
            }
            let slot = SEEN_N.fetch_add(1, Ordering::SeqCst);
            if slot < SLOTS {
                SEEN_PTR[slot].store(record.logger_name.as_ptr().cast_mut(), Ordering::SeqCst);
                SEEN_LEN[slot].store(record.logger_name.len(), Ordering::SeqCst);
            }
        }

        // Issue 3068: a capture sink that is not re-entrant waits in
        // nros_log's 4-deep hold queue whenever another test is logging,
        // and loses the record it waits for. This one only touches atomics
        // and never logs, which is the re-entrant contract.
        fn reentrant(&self) -> bool {
            true
        }
    }
    static SINK: NameCapturingSink = NameCapturingSink;
    static SINKS: &[&dyn nros_log::LogSink] = &[&SINK];

    fn captured_name(slot: usize) -> &'static str {
        let ptr = SEEN_PTR[slot].load(Ordering::SeqCst);
        let len = SEEN_LEN[slot].load(Ordering::SeqCst);
        assert!(!ptr.is_null(), "no record reached the sink for slot {slot}");
        // SAFETY: written by the sink above from a `&'static str` whose bytes
        // live in nros-log's static arena or in a `&'static` literal.
        let bytes = unsafe { core::slice::from_raw_parts(ptr.cast_const(), len) };
        core::str::from_utf8(bytes).expect("a logger name is UTF-8 by construction")
    }

    fn node_named(name: &str) -> nros_cpp_node_t {
        let mut node = nros_cpp_node_t {
            executor: core::ptr::null_mut(),
            name: [0u8; NROS_CPP_NAME_LEN],
            namespace: [0u8; NROS_CPP_NAMESPACE_LEN],
            node_id: 0,
            _reserved: [0u8; NROS_CPP_NODE_RESERVED],
            qos_overrides: core::ptr::null(),
            qos_overrides_len: 0,
        };
        node.name[..name.len()].copy_from_slice(name.as_bytes());
        node
    }

    fn logger_of(node: &nros_cpp_node_t) -> &'static nros_log::Logger {
        let raw = unsafe { nros_cpp_node_get_logger(node) };
        assert!(!raw.is_null(), "an initialized node must have a logger");
        // SAFETY: the accessor returns a `&'static nros_log::Logger` cast to
        // `*const c_void`; this is the inverse of that cast.
        unsafe { &*raw.cast::<nros_log::Logger>() }
    }

    /// The acceptance sentence, on the C++ accessor: two nodes, two names, and
    /// the names the emitted records carry are the nodes' own.
    #[test]
    fn two_cpp_nodes_emit_under_their_own_names() {
        nros_log::init(SINKS);

        const TALKER: &str = "w5_cpp_talker";
        const LISTENER: &str = "w5_cpp_listener";

        let talker = node_named(TALKER);
        let listener = node_named(LISTENER);
        let talker_logger = logger_of(&talker);
        let listener_logger = logger_of(&listener);

        assert!(
            !core::ptr::eq(talker_logger, listener_logger),
            "both nodes resolved to ONE logger, named `{}` — the shape W5 \
             removed, where no record can say which node emitted it",
            talker_logger.name()
        );
        assert_eq!(talker_logger.name(), TALKER);
        assert_eq!(listener_logger.name(), LISTENER);
        assert_ne!(
            talker_logger.name(),
            nros_log::DEFAULT_LOGGER.name(),
            "a node whose logger is the catch-all names no node"
        );

        nros_log::log_info!(talker_logger, "{}", MARKER);
        nros_log::log_info!(listener_logger, "{}", MARKER);
        // Issue 2778 -- a record raised while another test's thread holds
        // nros-log's dispatch guard is held and delivered later (issue 2000),
        // so drive delivery, boundedly, before counting. Not re-raised: this
        // test counts its records, and a re-raise would add one.
        for _ in 0..1_000_000 {
            if SEEN_N.load(Ordering::SeqCst) >= 2 {
                break;
            }
            nros_log::flush();
            core::hint::spin_loop();
        }

        assert_eq!(
            SEEN_N.load(Ordering::SeqCst),
            2,
            "expected exactly the two marker records this test emitted"
        );
        assert_eq!(captured_name(0), TALKER);
        assert_eq!(captured_name(1), LISTENER);
        assert_ne!(
            captured_name(0),
            captured_name(1),
            "two nodes in one image must emit under DISTINCT logger names"
        );
    }
}

// ============================================================================
// Spin
// ============================================================================

/// Drive transport I/O and dispatch any registered callbacks.
///
/// Call this periodically so subscriptions can receive data.
///
/// # Parameters
/// * `handle` — Opaque executor handle from `nros_cpp_init()`.
/// * `timeout_ms` — Maximum time to block waiting for I/O (milliseconds).
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_spin_once(
    handle: *mut c_void,
    timeout_ms: i32,
) -> nros_cpp_ret_t {
    // SAFETY: the caller's contract is `spin_once_for`'s.
    unsafe {
        spin_once_for(
            handle,
            core::time::Duration::from_millis(timeout_ms.max(0) as u64),
        )
    }
}

/// [`nros_cpp_spin_once`] with its budget as a [`core::time::Duration`], so a
/// caller that holds a finer deadline (`nros_cpp_spin_until_clock`) does not
/// round it to the millisecond the C ABI speaks (issue 2965).
///
/// # Safety
/// As [`nros_cpp_spin_once`].
#[cfg(feature = "rmw-cffi")]
unsafe fn spin_once_for(handle: *mut c_void, timeout: core::time::Duration) -> nros_cpp_ret_t {
    // Issue 1556 (c) -- an application census writes and exits at its first
    // blocking call, instead of blocking.
    crate::census_finish_application_if_armed();
    if handle.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let ctx = handle as *mut CppContext;
    // Read ONLY the tag until it is proven to be ours (as `cpp_ctx_checked`).
    // SAFETY: the caller's contract: a handle from `nros_cpp_init`; the tag is
    // read through the raw pointer, creating no reference.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) } != CPP_CONTEXT_TAG {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // phase-509 P9b item 2 (RFC-0108 "As built in P9b") -- the pass runs
    // over raw pointers, with no `&mut CppContext` or `&mut Executor` live
    // across it: with a lock that has a thread identity installed, the pass
    // releases it around each callback, and another thread (a level's
    // worker, an FFI caller) then takes it and its own reference. The
    // executor pointer is read raw, the lock taken through it first.
    //
    // SAFETY: the tag proved the context; a raw read of a field written once
    // at open, before any second thread can hold the handle.
    let exec =
        unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *mut CppExecutor) };
    // SAFETY: `exec` is the context's live executor; the lock is taken
    // before anything below reads the context.
    let _lock = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
    // Issue 0290 — refuse to re-enter from inside a callback. Without this a
    // blocking helper called during dispatch (`Client::call`, `Future::wait`,
    // which loop on this fn) would start a second pass while the outer one
    // is still dispatching. `Future::wait` treats REENTRANT as non-transient
    // and propagates it, so the caller gets `ErrorCode::Reentrant` rather
    // than corruption. The flag is a raw place, read and written only under
    // the lock (the pass returns holding it again).
    // SAFETY: a place projection through the proven context; no reference.
    let in_dispatch = unsafe { core::ptr::addr_of_mut!((*ctx).c.in_dispatch) };
    // Phase-573 W3 -- through the one refusal; it clears the flag when it
    // drops, after the pass, with `_lock` still held (dropped after it).
    // SAFETY: the tag proved the context; the lock serialises the flag.
    let Some(_dispatch) = (unsafe { RawDispatchGuard::enter(in_dispatch, exec) }) else {
        return NROS_CPP_RET_REENTRANT;
    };
    // Phase 127.C.4 — the prior Zephyr+std bypass (drive_io(0) + msleep)
    // starved reliable XRCE retransmission on the server side and
    // skipped arena dispatch on the client side; the underlying
    // condvar hang it worked around is gated off in
    // `Executor::spin_once` for Zephyr+std, so a normal spin runs the
    // transport for the full timeout via UDP recv and fires the arena
    // trampolines.
    //
    // SAFETY: the calling thread holds the lock once (`_lock`); no reference
    // to the executor or the context is live across the pass.
    let _ = unsafe { CppExecutor::spin_once_shared(exec, timeout) };
    NROS_CPP_RET_OK
}

/// Drain the ready set without waiting — rclcpp's `spin_some(max_duration)`
/// (the C++ half of the `cpp:Executor::spin_some` ledger row, whose
/// Rust half is `nros_node::Executor::spin_some`).
///
/// A forwarder to that Rust method, so the two languages share one drain: it
/// re-runs a zero-timeout `spin_once` until a pass does no work, and checks
/// `max_ms` BETWEEN passes (a floor, not a ceiling — a single long callback
/// overruns it). `max_ms == 0` means no limit, rclcpp's own default. A
/// non-zero `max_ms` on an executor with no clock is refused with
/// `NROS_CPP_RET_UNSUPPORTED`, never turned into an unbounded drain (issue
/// 0709); the Rust side logs why.
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_spin_some(handle: *mut c_void, max_ms: u32) -> nros_cpp_ret_t {
    crate::census_finish_application_if_armed();
    if handle.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let ctx = handle as *mut CppContext;
    // RFC-0108 D9 (issue 2675) -- as `nros_cpp_spin_once`: a callback this
    // drain runs may call back into the executor through the handle, so no
    // reference to the context or the executor is held across it.
    // SAFETY: the caller's contract; the tag is read raw.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) } != CPP_CONTEXT_TAG {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // SAFETY: the tag proved the context; a raw read of a field written once
    // at open.
    let exec =
        unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *mut CppExecutor) };
    // SAFETY: `exec` is the context's live executor; the lock is taken
    // before anything below reads the context.
    let _lock = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
    // Issue 0290 — the same re-entry refusal `nros_cpp_spin_once` makes.
    // SAFETY: a place projection through the proven context; no reference.
    let in_dispatch = unsafe { core::ptr::addr_of_mut!((*ctx).c.in_dispatch) };
    // Phase-573 W3 -- through the one refusal, as `nros_cpp_spin_once`.
    // SAFETY: the tag proved the context; the lock serialises the flag.
    let Some(_dispatch) = (unsafe { RawDispatchGuard::enter(in_dispatch, exec) }) else {
        return NROS_CPP_RET_REENTRANT;
    };
    // SAFETY: the calling thread holds the lock (`_lock`); no reference to
    // the executor or the context is live across the drain.
    let ret = unsafe {
        CppExecutor::spin_some_raw(exec, core::time::Duration::from_millis(max_ms as u64))
    };
    match ret {
        Ok(()) => NROS_CPP_RET_OK,
        Err(_) => NROS_CPP_RET_UNSUPPORTED,
    }
}

/// The budget [`nros_cpp_entry_spin_budget_ms`] answers
/// when every source of work can end the executor's park, in milliseconds.
///
/// A PX4 sched task's park slot reads a bound that reaches this budget as "no
/// deadline", and clears its work item's schedule instead of arming it.
/// Equal to `nros_node::ENTRY_IDLE_BUDGET` by the assertion
/// below, so the header constant cannot drift from the executor.
pub const NROS_CPP_ENTRY_IDLE_BUDGET_MS: i32 = 60_000;

const _: () =
    assert!(nros_node::ENTRY_IDLE_BUDGET.as_millis() == NROS_CPP_ENTRY_IDLE_BUDGET_MS as u128);

/// The budget an entry loop passes to
/// [`nros_cpp_spin_once`], in milliseconds.
///
/// `Executor::entry_spin_budget`: up to a minute when every session of the
/// executor can end its park (an arrival, a cancel and a hosted termination
/// all post its wake object), else the 10 ms slice every entry used before.
/// The park itself ends at the next deadline the executor knows, so this is
/// not a cadence. Returns 10 for a handle that is not a context.
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_entry_spin_budget_ms(handle: *mut c_void) -> i32 {
    const SLICE_MS: i32 = nros_node::ENTRY_POLL_BUDGET.as_millis() as i32;
    if handle.is_null() {
        return SLICE_MS;
    }
    let ctx = handle as *mut CppContext;
    // SAFETY: as `nros_cpp_spin_once`: only the tag is read until it proves
    // the context, then the executor pointer written once at open.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) } != CPP_CONTEXT_TAG {
        return SLICE_MS;
    }
    let exec =
        unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *mut CppExecutor) };
    if exec.is_null() {
        return SLICE_MS;
    }
    // SAFETY: the context's live executor; a read of its session readiness
    // and enrolled components, taken by the thread that spins it.
    let budget = unsafe { &*exec }.entry_spin_budget();
    budget.as_millis().min(i32::MAX as u128) as i32
}

/// `$NROS_ENTRY_SPIN_MS`, the bounded spin of a C or C++ entry, in
/// milliseconds (saturated at `u32::MAX`), or 0 for an unbounded one (unset,
/// `0`, `forever`, not a number, or a target with no environment).
///
/// The row's one reader, `nros_env`, for the two C funnels that cannot call
/// it in Rust (`<rclcpp/detail/main.hpp>`'s `component_spin_loop` and
/// `nros_rtos_run_components.c`). Every target: an RTOS image answers 0, so
/// neither funnel needs a hosted guard.
// RFC-0140 D11 (phase-581 W15).
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_entry_spin_ms() -> u32 {
    nros_env::nros_env_entry_spin_ms()
}

/// Spin the executor for `duration_ms`, budgeted by WALL-CLOCK time.
///
/// The single budgeted-spin entry point. `rclcpp::spin()` and
/// `Executor::spin()` were hand-rolled loops in the C++ headers; one of them
/// (`nros.hpp`) still budgeted by ITERATION count (`elapsed += poll_ms`), the
/// exact defect `Executor::spin` documents as fixed — an early
/// `spin_once` return on a signaled wake collapsed the loop into milliseconds.
/// Consolidating the loop here (identical to `Future::wait`'s wall-clock budget)
/// gives every caller the correct behavior with one implementation.
///
/// Runs at least one `spin_once(poll_ms)`; returns the first non-OK code, else
/// the last. `duration_ms == 0` spins exactly once.
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_spin_for(
    handle: *mut c_void,
    duration_ms: u32,
    poll_ms: i32,
) -> nros_cpp_ret_t {
    if handle.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let start_ns = nros_cpp_time_ns();
    let budget_ns = (duration_ms as u64) * 1_000_000;
    loop {
        // phase-521 W6 — never spin past the end of the budget: an entry now
        // passes its idle budget (up to a minute) as `poll_ms`.
        let left_ms = budget_ns
            .saturating_sub(nros_cpp_time_ns() - start_ns)
            .div_ceil(1_000_000)
            .max(1);
        let slice = (poll_ms.max(0) as u64).min(left_ms) as i32;
        let last = unsafe { nros_cpp_spin_once(handle, slice) };
        if last != NROS_CPP_RET_OK {
            return last;
        }
        if nros_cpp_time_ns() - start_ns >= budget_ns {
            return last;
        }
        // Issue 1732 — a guarded termination signal ends the budget early, so
        // a bounded native entry closes its session instead of dying with it.
        // Never set unless a hosted runner installed the guard.
        if nros_platform::termination::requested() {
            return last;
        }
    }
}

/// Spin until `clock` reads at least `deadline_ns` — the loop behind
/// `rclcpp::Clock::sleep_until` / `sleep_for`.
///
/// A sleep on a single-threaded image must not starve the
/// transport, so this DRIVES the executor for the whole wait, as
/// `nros_cpp_spin_for` does for a wall budget (and for the same reason it lives
/// here, once: a wrapper looping over `spin_once` is thin-wrapper violation class 2). The
/// deadline is on `clock` itself, so a ROS-time clock driven by a simulator's
/// `/clock` wakes when SIMULATED time arrives, which no wall budget can say.
///
/// Returns `NROS_CPP_RET_OK` once the clock reaches the deadline (immediately
/// if it already has), the first non-OK `spin_once` (~~`REENTRANT`~~ from inside a
/// callback), or `NROS_CPP_RET_TIMEOUT` when a guarded termination signal ends
/// the wait early.
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`; `clock` a
/// valid, initialised `rcl_clock_t`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_spin_until_clock(
    handle: *mut c_void,
    clock: *const c_void,
    deadline_ns: i64,
    poll_ms: i32,
) -> nros_cpp_ret_t {
    if handle.is_null() || clock.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let clock = clock as *const nros_c::rcl_clock_t;
    loop {
        let mut now: i64 = 0;
        if unsafe { nros_c::rcl_clock_get_now(clock, &mut now) } != nros_c::RCL_RET_OK {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        if now >= deadline_ns {
            return NROS_CPP_RET_OK;
        }
        // Never wait longer than the time left. Issue 2965 -- in nanoseconds,
        // not rounded up to a millisecond: the executor's park rounds the
        // bound up to the port's own granularity, so a sub-millisecond
        // remainder neither busy-spins nor overshoots by most of a
        // millisecond.
        let left = core::time::Duration::from_nanos((deadline_ns - now) as u64);
        let wait = if poll_ms <= 0 {
            left
        } else {
            left.min(core::time::Duration::from_millis(poll_ms as u64))
        };
        // SAFETY: the caller's contract.
        let last = unsafe { spin_once_for(handle, wait) };
        if last != NROS_CPP_RET_OK {
            return last;
        }
        // Issue 1732 — as `nros_cpp_spin_for`.
        if nros_platform::termination::requested() {
            return NROS_CPP_RET_TIMEOUT;
        }
    }
}

/// Spin until cancelled (blocking) — the loop behind `rclcpp::Executor::spin()`.
///
/// The C++ header used to run this loop itself, on
/// `while (initialized_)`, which made `shutdown()` the ONLY way out — and
/// `shutdown()` calls `nros_cpp_fini`, so stopping a spin cost the whole
/// middleware session and a fresh discovery round on the way back. That is also
/// the thin-wrapper audit's violation class 2 (a polling loop that spins the executor from
/// inside the wrapper), and an earlier fix already moved the BOUNDED loop here for
/// the same reason. This is the unbounded sibling.
///
/// Exits when [`nros_cpp_executor_cancel`] is called from a signal handler or
/// another thread, or on the first non-OK `spin_once`. Clears any pending cancel
/// on entry — a cancel raised before this spin started is not a cancel of this
/// spin — and reports `nros_cpp_executor_is_spinning() == true` for the
/// duration.
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_spin(handle: *mut c_void, poll_ms: i32) -> nros_cpp_ret_t {
    // Every `&mut CppContext` below is derived, used and dropped inside its own
    // block: `nros_cpp_spin_once` re-derives one from the same handle, so
    // holding one across that call would be two live `&mut` to one object.
    {
        let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        ctx.executor.enter_spin_loop();
    }
    let mut last = NROS_CPP_RET_OK;
    loop {
        let cancelled = {
            let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
                break;
            };
            ctx.executor.is_halted()
        };
        if cancelled {
            break;
        }
        last = unsafe { nros_cpp_spin_once(handle, poll_ms) };
        if last != NROS_CPP_RET_OK {
            break;
        }
    }
    if let Some(ctx) = unsafe { cpp_ctx_checked(handle) } {
        ctx.executor.exit_spin_loop();
    }
    last
}

/// Ask a spinning executor to stop — `rclcpp::Executor::cancel`.
///
/// # ADOPT-BOUNDED
///
/// Sets a flag the spin loop observes at the NEXT POLL BOUNDARY, so it returns
/// BEFORE spinning has actually stopped; [`nros_cpp_executor_is_spinning`] is
/// the observable that tells you when it has. The boundary is one `poll_ms`
/// wide.
///
/// Does NOT tear down the session — that is `nros_cpp_fini`, and collapsing the
/// two is what made a C++ mode change cost a discovery round.
///
/// # Safety
/// `handle` must be a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_cancel(handle: *mut c_void) -> nros_cpp_ret_t {
    let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    ctx.executor.cancel();
    NROS_CPP_RET_OK
}

/// Is a spin loop running on this executor right now? The C++ face
/// of `rclcpp::Executor::is_spinning`.
///
/// A different question from `ok()`, which answers "is this executor
/// INITIALISED". Between [`nros_cpp_executor_cancel`] and the loop's next poll
/// boundary the cancel is in and the spin is still running; this is what says
/// which.
///
/// `false` for a null or unusable handle — a predicate with no error channel.
///
/// # Safety
/// `handle` must be null or a valid handle returned by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_is_spinning(handle: *mut c_void) -> bool {
    let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return false;
    };
    ctx.executor.is_spinning()
}

/// Session-level connectivity probe.
///
/// Wire-level round-trip ("is the peer / agent / router reachable?")
/// with `timeout_ms` budget. Returns `NROS_CPP_RET_OK` on reply,
/// `NROS_CPP_RET_TIMEOUT` on no reply, `NROS_CPP_RET_UNSUPPORTED`
/// when the active backend can't probe. Mirrors micro-ROS's
/// `rmw_uros_ping_agent`.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_ping(
    handle: *mut c_void,
    timeout_ms: i32,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    match ctx.executor.ping(timeout_ms) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Timeout)) => {
            NROS_CPP_RET_TIMEOUT
        }
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
            NROS_CPP_RET_UNSUPPORTED
        }
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// Visit one node on the graph. `enclave` is NULL where the
/// backend tracks none. Strings are BORROWED for the call. Return `false` to
/// stop.
pub type nros_cpp_node_visit_fn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        node_name: *const core::ffi::c_char,
        node_namespace: *const core::ffi::c_char,
        enclave: *const core::ffi::c_char,
    ) -> bool,
>;

/// Visit one name and the types on it. `types_count` may be 0 on
/// a partially discovered graph. Strings are BORROWED. Return `false` to stop.
pub type nros_cpp_names_and_types_visit_fn = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        name: *const core::ffi::c_char,
        types: *const *const core::ffi::c_char,
        types_count: usize,
    ) -> bool,
>;

/// Every node on the graph, with its namespace.
///
/// Reports what has been DISCOVERED and never blocks: an empty enumeration
/// means "nobody seen yet", not "nobody exists". `NROS_CPP_RET_UNSUPPORTED`
/// from a backend with no graph, which stays distinct from an empty one.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_node_names(
    handle: *mut c_void,
    visit: nros_cpp_node_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(visit) = visit else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    const NAME_MAX: usize = 256;
    let mut cb = |name: &str, ns: &str, enclave: Option<&str>| -> bool {
        // NUL-terminated on the stack; the contract borrows for the call only.
        // A name that does not fit is SKIPPED, never truncated — a truncated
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
        unsafe {
            visit(
                ctx,
                name_buf.as_ptr() as *const core::ffi::c_char,
                ns_buf.as_ptr() as *const core::ffi::c_char,
                enc_ptr,
            )
        }
    };
    match cpp.executor.get_node_names(&mut cb) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
            NROS_CPP_RET_UNSUPPORTED
        }
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// The shared body for the two names-and-types entry points below.
///
/// A private helper rather than a macro: cbindgen does not expand macros, so a
/// macro-generated `#[no_mangle]` gets no header declaration and is uncallable
/// from C++ while every Rust signal stays green. Measured on the C side in this
/// same phase — see `nros-c/tests/compile/graph_query_entry_points.c`.
///
/// # Safety
/// Same contract as its callers.
#[cfg(feature = "rmw-cffi")]
unsafe fn cpp_names_and_types(
    handle: *mut c_void,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
    services: bool,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(visit) = visit else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    const NAME_MAX: usize = 256;
    const TYPES_MAX: usize = 8;
    let mut cb = |name: &str, types: &[&str]| -> bool {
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
        unsafe {
            visit(
                ctx,
                name_buf.as_ptr() as *const core::ffi::c_char,
                ptrs.as_ptr(),
                n,
            )
        }
    };
    let r = if services {
        cpp.executor.get_service_names_and_types(&mut cb)
    } else {
        cpp.executor.get_topic_names_and_types(&mut cb)
    };
    match r {
        Ok(()) => NROS_CPP_RET_OK,
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
            NROS_CPP_RET_UNSUPPORTED
        }
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// Every topic on the graph, with the types on it. One call per
/// distinct TOPIC.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_topic_names_and_types(
    handle: *mut c_void,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_names_and_types(handle, visit, ctx, false) }
}

/// Every service on the graph, with its types.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_service_names_and_types(
    handle: *mut c_void,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_names_and_types(handle, visit, ctx, true) }
}

/// Which graph count [`cpp_count_on_topic`] asks for.
#[cfg(feature = "rmw-cffi")]
#[derive(Clone, Copy)]
enum CppGraphCount {
    Publishers,
    Subscribers,
    /// Issue 1978 — the name is a SERVICE name.
    Clients,
    /// Issue 1978 — the name is a SERVICE name.
    Services,
}

/// The shared body for the four counts.
///
/// # Safety
/// Same contract as its callers.
#[cfg(feature = "rmw-cffi")]
unsafe fn cpp_count_on_topic(
    handle: *mut c_void,
    topic_name: *const core::ffi::c_char,
    out_count: *mut usize,
    kind: CppGraphCount,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if topic_name.is_null() || out_count.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Ok(topic) = (unsafe { core::ffi::CStr::from_ptr(topic_name) }).to_str() else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let r = match kind {
        CppGraphCount::Publishers => cpp.executor.count_publishers(topic),
        CppGraphCount::Subscribers => cpp.executor.count_subscribers(topic),
        CppGraphCount::Clients => cpp.executor.count_clients(topic),
        CppGraphCount::Services => cpp.executor.count_services(topic),
    };
    match r {
        Ok(n) => {
            unsafe { *out_count = n };
            NROS_CPP_RET_OK
        }
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
            NROS_CPP_RET_UNSUPPORTED
        }
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// How many publishers are visible on `topic_name`. The count
/// reflects what has been DISCOVERED and is never a proof of absence.
///
/// # Safety
/// `handle` must be a valid `CppContext`; `topic_name` NUL-terminated;
/// `out_count` writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_count_publishers(
    handle: *mut c_void,
    topic_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> nros_cpp_ret_t {
    unsafe { cpp_count_on_topic(handle, topic_name, out_count, CppGraphCount::Publishers) }
}

/// How many subscribers are visible on `topic_name`.
///
/// # Safety
/// `handle` must be a valid `CppContext`; `topic_name` NUL-terminated;
/// `out_count` writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_count_subscribers(
    handle: *mut c_void,
    topic_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> nros_cpp_ret_t {
    unsafe { cpp_count_on_topic(handle, topic_name, out_count, CppGraphCount::Subscribers) }
}

/// How many service clients are visible on `service_name`
/// (Jazzy `rclcpp::Node::count_clients`). A backend with no graph answers
/// `NROS_CPP_RET_UNSUPPORTED`, never a 0.
///
/// # Safety
/// `handle` must be a valid `CppContext`; `service_name` NUL-terminated;
/// `out_count` writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_count_clients(
    handle: *mut c_void,
    service_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> nros_cpp_ret_t {
    unsafe { cpp_count_on_topic(handle, service_name, out_count, CppGraphCount::Clients) }
}

/// How many service servers are visible on `service_name`
/// (Jazzy `rclcpp::Node::count_services`).
///
/// # Safety
/// `handle` must be a valid `CppContext`; `service_name` NUL-terminated;
/// `out_count` writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_count_services(
    handle: *mut c_void,
    service_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> nros_cpp_ret_t {
    unsafe { cpp_count_on_topic(handle, service_name, out_count, CppGraphCount::Services) }
}

/// One discovered endpoint on a topic. Strings BORROWED for the
/// call. No QoS: the GRANTED profile is what would answer "why is nothing
/// arriving", no backend can read one back yet, and reporting the remote's
/// DECLARED profile would be a confident wrong answer.
#[repr(C)]
pub struct nros_cpp_endpoint_info_t {
    pub node_name: *const core::ffi::c_char,
    pub node_namespace: *const core::ffi::c_char,
    pub topic_type: *const core::ffi::c_char,
    pub is_publisher: bool,
    pub endpoint_gid: [u8; 24],
}

/// Visit one endpoint. Return `false` to stop.
pub type nros_cpp_endpoint_info_visit_fn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, info: *const nros_cpp_endpoint_info_t) -> bool>;

/// Shared body for the four `*_by_node` entry points.
///
/// # Safety
/// Same contract as its callers.
#[cfg(feature = "rmw-cffi")]
unsafe fn cpp_by_node(
    handle: *mut c_void,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
    kind: u8,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if node_name.is_null() || node_namespace.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(visit) = visit else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let (Ok(name), Ok(ns)) = (
        unsafe { core::ffi::CStr::from_ptr(node_name) }.to_str(),
        unsafe { core::ffi::CStr::from_ptr(node_namespace) }.to_str(),
    ) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    const NAME_MAX: usize = 256;
    const TYPES_MAX: usize = 8;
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
        unsafe {
            visit(
                ctx,
                name_buf.as_ptr() as *const core::ffi::c_char,
                ptrs.as_ptr(),
                count,
            )
        }
    };
    let r = match kind {
        0 => cpp
            .executor
            .get_publisher_names_and_types_by_node(name, ns, &mut cb),
        1 => cpp
            .executor
            .get_subscription_names_and_types_by_node(name, ns, &mut cb),
        2 => cpp
            .executor
            .get_service_names_and_types_by_node(name, ns, &mut cb),
        _ => cpp
            .executor
            .get_client_names_and_types_by_node(name, ns, &mut cb),
    };
    match r {
        Ok(()) => NROS_CPP_RET_OK,
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
            NROS_CPP_RET_UNSUPPORTED
        }
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// What one named node PUBLISHES.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_publisher_names_and_types_by_node(
    handle: *mut c_void,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_by_node(handle, node_name, node_namespace, visit, ctx, 0) }
}

/// What one named node SUBSCRIBES to.
///
/// `subscription`, not `subscriber`: the C++ surface takes rclcpp's vocabulary
/// (`create_subscription`, `Subscription<T>`, `get_subscriptions_info_by_topic`).
/// rclcpp has no `*_by_node` form for subscriptions at all, so the WORD comes
/// from its vocabulary rather than from a method it lacks. C says `subscriber`
/// because rcl does.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_subscription_names_and_types_by_node(
    handle: *mut c_void,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_by_node(handle, node_name, node_namespace, visit, ctx, 1) }
}

/// What services one named node SERVES.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_service_names_and_types_by_node(
    handle: *mut c_void,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_by_node(handle, node_name, node_namespace, visit, ctx, 2) }
}

/// What services one named node CALLS.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_client_names_and_types_by_node(
    handle: *mut c_void,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: nros_cpp_names_and_types_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_by_node(handle, node_name, node_namespace, visit, ctx, 3) }
}

/// Shared body for the two `*_info_by_topic` entry points.
///
/// # Safety
/// Same contract as its callers.
#[cfg(feature = "rmw-cffi")]
unsafe fn cpp_endpoint_info(
    handle: *mut c_void,
    topic_name: *const core::ffi::c_char,
    visit: nros_cpp_endpoint_info_visit_fn,
    ctx: *mut c_void,
    publishers: bool,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if topic_name.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(visit) = visit else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Ok(topic) = (unsafe { core::ffi::CStr::from_ptr(topic_name) }).to_str() else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    const NAME_MAX: usize = 256;
    let mut cb = |info: &nros_rmw::GraphEndpointInfo<'_>| -> bool {
        let mut name_buf = [0u8; NAME_MAX];
        let mut ns_buf = [0u8; NAME_MAX];
        let mut ty_buf = [0u8; NAME_MAX];
        if info.node_name.len() >= NAME_MAX
            || info.node_namespace.len() >= NAME_MAX
            || info.topic_type.len() >= NAME_MAX
        {
            return true;
        }
        name_buf[..info.node_name.len()].copy_from_slice(info.node_name.as_bytes());
        ns_buf[..info.node_namespace.len()].copy_from_slice(info.node_namespace.as_bytes());
        ty_buf[..info.topic_type.len()].copy_from_slice(info.topic_type.as_bytes());
        let c_info = nros_cpp_endpoint_info_t {
            node_name: name_buf.as_ptr() as *const core::ffi::c_char,
            node_namespace: ns_buf.as_ptr() as *const core::ffi::c_char,
            topic_type: ty_buf.as_ptr() as *const core::ffi::c_char,
            is_publisher: info.is_publisher,
            endpoint_gid: info.endpoint_gid,
        };
        unsafe { visit(ctx, &c_info as *const nros_cpp_endpoint_info_t) }
    };
    let r = if publishers {
        cpp.executor.get_publishers_info_by_topic(topic, &mut cb)
    } else {
        cpp.executor.get_subscriptions_info_by_topic(topic, &mut cb)
    };
    match r {
        Ok(()) => NROS_CPP_RET_OK,
        Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
            NROS_CPP_RET_UNSUPPORTED
        }
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// The publishers on `topic_name`.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_publishers_info_by_topic(
    handle: *mut c_void,
    topic_name: *const core::ffi::c_char,
    visit: nros_cpp_endpoint_info_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_endpoint_info(handle, topic_name, visit, ctx, true) }
}

/// The subscriptions on `topic_name`.
///
/// # Safety
/// `handle` must be a valid `CppContext` from `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_get_subscriptions_info_by_topic(
    handle: *mut c_void,
    topic_name: *const core::ffi::c_char,
    visit: nros_cpp_endpoint_info_visit_fn,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { cpp_endpoint_info(handle, topic_name, visit, ctx, false) }
}

// =============================================================================
// Phase 110.B / 110.C — SchedContext FFI for the C++ wrapper
// =============================================================================

/// `rclcpp::SchedClass` mirror.
#[cfg(feature = "rmw-cffi")]
#[repr(u8)]
pub enum nros_cpp_sched_class_t {
    Fifo = 0,
    Edf = 1,
    Sporadic = 2,
    BestEffort = 3,
    TimeTriggered = 4,
}

/// `rclcpp::Priority` mirror.
#[cfg(feature = "rmw-cffi")]
#[repr(u8)]
pub enum nros_cpp_priority_t {
    Critical = 0,
    Normal = 1,
    BestEffort = 2,
}

/// `rclcpp::DeadlinePolicy` mirror.
#[cfg(feature = "rmw-cffi")]
#[repr(u8)]
pub enum nros_cpp_deadline_policy_t {
    Released = 0,
    Activated = 1,
    Inherited = 2,
}

/// `rclcpp::SchedContext` mirror passed to
/// [`nros_cpp_create_sched_context`]. Time fields use `0` as
/// "absent" sentinel (mirrors the Rust `OptUs` newtype).
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
pub struct nros_cpp_sched_context_t {
    pub class: nros_cpp_sched_class_t,
    pub priority: nros_cpp_priority_t,
    pub deadline_policy: nros_cpp_deadline_policy_t,
    pub period_us: u32,
    pub budget_us: u32,
    pub deadline_us: u32,
    /// Opt-in OS-level priority for per-callback dispatch.
    pub os_pri: u8,
    /// TT-window offset within the executor's major frame.
    pub tt_window_offset_us: u32,
    /// TT-window length in microseconds.
    pub tt_window_duration_us: u32,
}

/// Identifier of the auto-created default `Fifo` SC.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_default_sched_context_id() -> u8 {
    0
}

/// Register a new scheduling context.
///
/// On success writes the new SC id through `out_sc_id` and returns
/// `NROS_CPP_RET_OK`. Returns `NROS_CPP_RET_INVALID_ARGUMENT` for null
/// pointers, `NROS_CPP_RET_ERROR` if `MAX_SC` is exhausted.
///
/// # Safety
/// All pointers must be valid; `handle` must be a context returned by
/// `nros_cpp_init`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_create_sched_context(
    handle: *mut c_void,
    cfg: *const nros_cpp_sched_context_t,
    out_sc_id: *mut u8,
) -> nros_cpp_ret_t {
    if cfg.is_null() || out_sc_id.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    use nros_node::executor::sched_context::{
        DeadlinePolicy, OptUs, Priority, SchedClass, SchedContext,
    };
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let cfg = unsafe { &*cfg };
    let sc = SchedContext {
        class: match cfg.class {
            nros_cpp_sched_class_t::Fifo => SchedClass::Fifo,
            nros_cpp_sched_class_t::Edf => SchedClass::Edf,
            nros_cpp_sched_class_t::Sporadic => SchedClass::Sporadic,
            nros_cpp_sched_class_t::BestEffort => SchedClass::BestEffort,
            // Phase 110.G refactor — TimeTriggered is now an
            // orthogonal slot annotation; route to Fifo + populate
            // tt_window_*.
            nros_cpp_sched_class_t::TimeTriggered => SchedClass::Fifo,
        },
        priority: match cfg.priority {
            nros_cpp_priority_t::Critical => Priority::Critical,
            nros_cpp_priority_t::Normal => Priority::Normal,
            nros_cpp_priority_t::BestEffort => Priority::BestEffort,
        },
        deadline_policy: match cfg.deadline_policy {
            nros_cpp_deadline_policy_t::Released => DeadlinePolicy::Released,
            nros_cpp_deadline_policy_t::Activated => DeadlinePolicy::Activated,
            nros_cpp_deadline_policy_t::Inherited => DeadlinePolicy::Inherited,
        },
        period_us: OptUs::from_us(cfg.period_us),
        budget_us: OptUs::from_us(cfg.budget_us),
        deadline_us: OptUs::from_us(cfg.deadline_us),
        os_pri: cfg.os_pri,
        // W3b.5 — no C++ surface for the deadline-miss action yet
        // (Rust-only until a consumer exists; phase-296 W3b.5 note).
        deadline_action: Default::default(),
        tt_window_offset_us: OptUs::from_us(cfg.tt_window_offset_us),
        tt_window_duration_us: OptUs::from_us(cfg.tt_window_duration_us),
    };
    match ctx.executor.create_sched_context(sc) {
        Ok(id) => {
            unsafe { *out_sc_id = id.0 };
            NROS_CPP_RET_OK
        }
        // issue 1198 — NAME THE KNOB. `NROS_EXECUTOR_MAX_SC` is derived per
        // image since phase-448 W6 (slot 0 plus one per sched task the schedule can
        // create); a context created by hand through this entry point is
        // declared nowhere, and a bare `NROS_CPP_RET_FULL` made that
        // under-count silent. The text is `NodeError::NoSchedContextSlot`'s
        // own Display, written once.
        Err(e) => {
            cpp_diag!(
                "create_sched_context: {} — this image's NROS_EXECUTOR_MAX_SC \
                 is derived from its schedule, and a context created by hand \
                 is declared nowhere. State the knob.",
                e
            );
            NROS_CPP_RET_FULL
        }
    }
}

/// Create a scheduling context from a RAW sched task policy, routing
/// through the **common backend** [`nros_node::executor::sched_context::SchedContext::from_sched_task_policy`]
/// so the C++ entry codegen never re-derives the class/budget/period/deadline
/// mapping. This is the single-source-of-truth shared with the Rust runtime
/// (`ExecutorNodeRuntime::apply_sched_task_sched_policy`) — the C++ single-executor
/// entry path emits a call to THIS instead of building an
/// `nros_cpp_sched_context_t` field-by-field, so a `real_time` sched task lowers to
/// the same Sporadic SC on every language.
///
/// `class` / `deadline_policy` are NUL-terminated UTF-8 or null (= absent);
/// `period_us` / `budget_us` / `deadline_us` use `0` as the absent sentinel.
/// A sched task with no real-time policy yields a `Fifo` SC carrying only `os_pri`
/// (byte-identical to the pre-policy single-executor SC). When the policy is
/// `time_triggered`, the major-frame dispatcher is registered on the executor
/// as a side effect (same as the Rust path).
///
/// On success writes the new SC id through `out_sc_id` and returns
/// `NROS_CPP_RET_OK`.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`; `class` and
/// `deadline_policy` must each be null or a NUL-terminated C string;
/// `out_sc_id` must be a valid `*mut u8`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_create_sched_context_from_policy(
    handle: *mut c_void,
    class: *const c_char,
    period_us: u64,
    budget_us: u64,
    deadline_us: u64,
    deadline_policy: *const c_char,
    os_pri: u8,
    out_sc_id: *mut u8,
) -> nros_cpp_ret_t {
    if out_sc_id.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    use nros_node::executor::sched_context::SchedContext;
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // null → None; a non-UTF-8 string is treated as absent (the bake already
    // validated the sched task vocabulary, so this only guards a caller ABI bug).
    let class_str = if class.is_null() {
        None
    } else {
        unsafe { core::ffi::CStr::from_ptr(class) }.to_str().ok()
    };
    let deadline_policy_str = if deadline_policy.is_null() {
        None
    } else {
        unsafe { core::ffi::CStr::from_ptr(deadline_policy) }
            .to_str()
            .ok()
    };
    let opt_u64 = |v: u64| if v == 0 { None } else { Some(v) };
    let (mut sc, tt_frame) = SchedContext::from_sched_task_policy(
        class_str,
        opt_u64(period_us),
        opt_u64(budget_us),
        opt_u64(deadline_us),
        deadline_policy_str,
    )
    .unwrap_or((SchedContext::new_fifo(), None));
    sc.os_pri = os_pri;
    if let Some(frame_us) = tt_frame {
        ctx.executor.register_time_triggered_dispatcher(frame_us);
    }
    match ctx.executor.create_sched_context(sc) {
        Ok(id) => {
            unsafe { *out_sc_id = id.0 };
            NROS_CPP_RET_OK
        }
        // issue 1198 — NAME THE KNOB. `NROS_EXECUTOR_MAX_SC` is derived per
        // image since phase-448 W6 (slot 0 plus one per sched task the schedule can
        // create); a context created by hand through this entry point is
        // declared nowhere, and a bare `NROS_CPP_RET_FULL` made that
        // under-count silent. The text is `NodeError::NoSchedContextSlot`'s
        // own Display, written once.
        Err(e) => {
            cpp_diag!(
                "create_sched_context: {} — this image's NROS_EXECUTOR_MAX_SC \
                 is derived from its schedule, and a context created by hand \
                 is declared nowhere. State the knob.",
                e
            );
            NROS_CPP_RET_FULL
        }
    }
}

/// Bind a registered callback to a scheduling context.
///
/// `handle` is the executor context; `callback_handle` is the index
/// returned from a previous `add_*` call; `sc_id` is from
/// [`nros_cpp_create_sched_context`].
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_bind_handle_to_sched_context(
    handle: *mut c_void,
    callback_handle: usize,
    sc_id: u8,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let h = nros_node::executor::HandleId::from_raw(callback_handle);
    let id = nros_node::executor::sched_context::SchedContextId(sc_id);
    match ctx.executor.bind_handle_to_sched_context(h, id) {
        Ok(()) => NROS_CPP_RET_OK,
        // An unknown handle or context, or a context that would split the
        // callback's group: `NROS_CPP_RET_INVALID_ARGUMENT` either way, and the
        // diagnostic names which (and the group).
        Err(e) => node_error_to_cpp_ret(e),
    }
}

/// Seed the `node_name → sched_context` table before the node
/// is built. Mirrors the W1 `Executor::bind_node_name_sched` via the C++ executor
/// handle; called by the emitted entry setup AFTER creating sched-context slots
/// and BEFORE constructing/configuring components (seed before build).
///
/// Covers every component shape (configure-shape C/C++ and rclcpp IS-A-node) since
/// every node funnels through `Executor::node_builder(name).build()` and
/// the builder looks up the table there. This dissolves the ordering problem at the emit level:
/// rclcpp-shape nodes are seeded here and pick up their sched task in the builder.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
/// `name` must be a valid null-terminated UTF-8 string.
/// `namespace_` may be NULL (defaults to `"/"`), otherwise must be a valid
/// null-terminated UTF-8 string.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_bind_node_name_sched(
    handle: *mut c_void,
    name: *const c_char,
    namespace_: *const c_char,
    sc_id: u8,
) -> nros_cpp_ret_t {
    if name.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let ns_str = if namespace_.is_null() {
        "/"
    } else {
        match unsafe { cstr_to_str(namespace_) } {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };
    match ctx.executor.bind_node_name_sched(
        name_str,
        ns_str,
        nros_node::executor::sched_context::SchedContextId(sc_id),
    ) {
        Ok(()) => NROS_CPP_RET_OK,
        // issue 1172 — a binding that does not fit is refused, not dropped: it
        // would leave the node on the wrong sched context silently.
        Err(e) => bind_err_to_ret(e),
    }
}

/// Seed the contract rank of the node
/// `(name, namespace)` before it is built. 0 is the most urgent; the entry
/// codegen emits the derivation's ranks normalised that way, one call per node,
/// before the node is created. Every callback the node then registers
/// dispatches in rank order inside its sched context's priority bucket; equal
/// ranks keep registration order. A node with no call holds rank 0.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
/// `name` must be a valid null-terminated UTF-8 string.
/// `namespace_` may be NULL (defaults to `"/"`), otherwise must be a valid
/// null-terminated UTF-8 string.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_bind_node_rank(
    handle: *mut c_void,
    name: *const c_char,
    namespace_: *const c_char,
    rank: u8,
) -> nros_cpp_ret_t {
    if name.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let ns_str = if namespace_.is_null() {
        "/"
    } else {
        match unsafe { cstr_to_str(namespace_) } {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };
    match ctx.executor.bind_node_rank(name_str, ns_str, rank) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => bind_err_to_ret(e),
    }
}

/// Bind the contract rank of one registered callback (0 is the most urgent):
/// it then dispatches at `rank` inside its sched context's priority bucket.
/// `callback_handle` is the handle a previous `add_*` / register call
/// returned.
///
/// Every callback of one callback group shares one rank, so the group runs on
/// one level and its callbacks never run at the same time. A rank that differs
/// from the rest of the callback's group is refused with
/// `NROS_CPP_RET_INVALID_ARGUMENT` and changes nothing (the diagnostic names
/// the group); move the whole group with `nros_cpp_bind_group_rank`.
/// `NROS_CPP_RET_INVALID_ARGUMENT` too for a handle that names no live
/// callback.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_bind_callback_rank(
    handle: *mut c_void,
    callback_handle: usize,
    rank: u8,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let h = nros_node::executor::HandleId::from_raw(callback_handle);
    match ctx.executor.bind_callback_rank(h, rank) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => node_error_to_cpp_ret(e),
    }
}

/// Seed the contract rank of callback group `group` of the node
/// `(name, namespace)`: every callback the group registers dispatches at
/// `rank` (0 is the most urgent). A group with no call takes its node's rank
/// (`nros_cpp_bind_node_rank`). The entry codegen emits one call per declared
/// group, before the node is created.
///
/// Called after some of the group's callbacks registered, it moves all of them
/// together.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
/// `name` and `group` must be valid null-terminated UTF-8 strings.
/// `namespace_` may be NULL (defaults to `"/"`), otherwise must be a valid
/// null-terminated UTF-8 string.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_bind_group_rank(
    handle: *mut c_void,
    name: *const c_char,
    namespace_: *const c_char,
    group: *const c_char,
    rank: u8,
) -> nros_cpp_ret_t {
    if name.is_null() || group.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let ns_str = if namespace_.is_null() {
        "/"
    } else {
        match unsafe { cstr_to_str(namespace_) } {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };
    let group_str = match unsafe { cstr_to_str(group) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    match ctx
        .executor
        .bind_group_rank(name_str, ns_str, group_str, rank)
    {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => bind_err_to_ret(e),
    }
}

/// One `BindError` → `nros_cpp_ret_t` mapping, for the four seams that record
/// a filter or sched binding.
///
/// issue 1172 — these all returned `NROS_CPP_RET_FULL` because the executor
/// answered `Err(())` and "full" was the only guess available. It can now say
/// WHICH, and the two are different bugs on the caller's side: a name longer
/// than its fixed storage is bad input, while a full table is an image that
/// declared more than it sized for (raise `NROS_EXECUTOR_MAX_*`). Written once
/// so the four sites cannot drift into four vocabularies.
#[cfg(feature = "rmw-cffi")]
fn bind_err_to_ret(e: nros_node::BindError) -> nros_cpp_ret_t {
    match e {
        nros_node::BindError::NameTooLong => NROS_CPP_RET_INVALID_ARGUMENT,
        nros_node::BindError::TableFull => NROS_CPP_RET_FULL,
    }
}

/// Seed the group → sched-context table for a specific
/// callback group of a named node. Call BEFORE the node is constructed (before
/// `nros_cpp_node_create`) so that the group's entities pick up the binding at
/// register time. Layering: group table > node-name table > default
/// (precedence). Mirror of `nros_cpp_bind_node_name_sched` at finer granularity.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
/// `name` must be a valid null-terminated UTF-8 string.
/// `namespace_` may be NULL (defaults to `"/"`), otherwise must be a valid
/// null-terminated UTF-8 string.
/// `group` must be a valid null-terminated UTF-8 string.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_bind_group_sched(
    handle: *mut c_void,
    name: *const c_char,
    namespace_: *const c_char,
    group: *const c_char,
    sc_id: u8,
) -> nros_cpp_ret_t {
    if name.is_null() || group.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let ns_str = if namespace_.is_null() {
        "/"
    } else {
        match unsafe { cstr_to_str(namespace_) } {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };
    let group_str = match unsafe { cstr_to_str(group) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    match ctx.executor.bind_group_sched(
        name_str,
        ns_str,
        group_str,
        nros_node::executor::sched_context::SchedContextId(sc_id),
    ) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => bind_err_to_ret(e),
    }
}

/// Phase 305 W3 (issue 0255) — declare one launch `<remap from= to=/>` rule for
/// the node identified by `(node_name, node_namespace)`. Call BEFORE the node's
/// component registers its entities (the entry codegen emits these right after
/// `nros_cpp_node_create`); every subsequent entity registration resolves its
/// source name through the executor-side remap table (`~`/relative expansion +
/// exact-FQN match, first rule wins). Errors on a full table / oversized string
/// so a dropped routing rule is never silent.
///
/// # Safety
/// `handle` must be a context returned by `nros_cpp_init`.
/// `node_name`, `from`, `to` must be valid null-terminated UTF-8 strings.
/// `node_namespace` may be NULL (defaults to `"/"`), otherwise must be a valid
/// null-terminated UTF-8 string.
/// Fraction of a thread's stack that must stay unused before
/// `stack-headroom-runtime` complains: one eighth, 12.5 %.
///
/// A power of two so the derivation is a shift, and conservative enough that a
/// healthy sched task never trips it — a bound a healthy sched task trips is noise, and
/// noise gets muted, which costs more than having no bound at all.
const STACK_HEADROOM_DIVISOR: usize = 8;

/// Derive a default minimum-headroom bound from the stack a sched task was actually
/// created with.
///
/// `check_stack_headroom` documents why the bound is a DECLARATION rather than
/// a percentage: *"the executor never sees `stack_bytes` — it lives in the
/// spawn attr and goes no further"*, and FreeRTOS reports a high-water mark
/// without the size it was taken against, so the executor cannot compute a
/// fraction even in principle.
///
/// The board can. `zephyr_run_sched_tasks.c` and its FreeRTOS mirror hold
/// `stack_bytes` because they just created the thread with it, so they are in
/// a position to make the declaration on the sched task's behalf. That is what this
/// is for: the policy lives HERE, in one place, rather than being spelled
/// twice in two board files that would drift.
///
/// `0` in gives `0` out — a sched task that declared no stack size has made no claim
/// to derive from, and `0` is the rule's own "no declaration" sentinel, which
/// leaves it off.
pub(crate) fn derive_min_stack_headroom(stack_bytes: usize) -> usize {
    stack_bytes / STACK_HEADROOM_DIVISOR
}

/// Set the minimum stack headroom from the stack the thread was created with,
/// using the default fraction.
///
/// Boards call this BEFORE the sched task's `setup()`, which is what makes an
/// explicit `nros_cpp_executor_set_min_stack_headroom` inside `setup` win:
/// declared beats derived by ordering, with no precedence logic to keep in
/// step. Same shape as `set_spin_nominal_us`.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_derive_min_stack_headroom(
    handle: *mut c_void,
    stack_bytes: usize,
) -> nros_cpp_ret_t {
    unsafe {
        nros_cpp_executor_set_min_stack_headroom(handle, derive_min_stack_headroom(stack_bytes))
    }
}

/// Declare the minimum stack headroom this executor's thread must keep, in
/// bytes. `0` (the default) leaves the `stack-headroom-runtime` rule off.
///
/// Exists because the bound cannot be derived from anything the executor can
/// see. It never receives `stack_bytes` -- that lives in the spawn attr and
/// goes no further -- and no portable query returns a task's total stack, so
/// neither an absolute floor nor a percentage can be inferred. The entry that
/// spawned the thread is the only party that knows what it handed over, and
/// on a C++ image that entry is on this side of the ABI.
///
/// Call from a sched task's `setup(executor)`, beside the other declarations the
/// generated entry already makes there.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_min_stack_headroom(
    handle: *mut c_void,
    bytes: usize,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    ctx.executor.set_min_stack_headroom_bytes(bytes);
    NROS_CPP_RET_OK
}

// ---------------------------------------------------------------------------
// phase-462 W1 (RFC-0052) -- the contract monitor table, from the C++ side of
// the ABI.
//
// A Rust entry installs `&'static [MonitorSpec]` through
// `Executor::set_monitor_table`; the spec names its counter cell by reference
// and its topic by `&'static str`, neither of which a C++ TU can spell. So the
// generated C++ entry bakes the ROWS in a C layout and hands the runtime a
// static byte buffer to build the Rust table in. Nothing is decided here: the
// rows are `model_ingest::monitor_rows` / `age_rows` rendered by `emit_cpp`,
// the table is the executor's own type, the storage is the entry's. An
// uncontracted image emits no rows, no buffer and no call, which is RFC-0052's
// zero-cost claim by construction rather than by dead-code elimination.
// ---------------------------------------------------------------------------

/// One contracted publisher row as the generated C++ entry bakes it: the C
/// spelling of `nros_node::executor::monitor::MonitorSpec` minus the cell,
/// which `nros_cpp_install_monitors` allocates inside the caller's storage.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_monitor_row_t {
    /// Topic EXACTLY as the node passes it to `create_publisher`;
    /// NUL-terminated UTF-8 with static lifetime (a literal in the entry).
    pub topic: *const c_char,
    /// Endpoint ref (`<node FQN>/<endpoint>`), the violation report key;
    /// same lifetime rule as `topic`.
    pub fqn: *const c_char,
    /// Declared publisher guarantee, milli-Hz. 0 = no rate contract.
    pub min_rate_hz_milli: u32,
    /// Node-path budget (ms) for paths whose output is this endpoint.
    /// 0 = no latency contract.
    pub max_latency_ms: u32,
    /// phase10-B3 -- the topic of the input that triggers the route to this
    /// output, as the node passes it to `create_subscription`; NULL = no
    /// route. Same lifetime rule as `topic`. A row baked before this field
    /// existed initialises it to NULL.
    pub route_trigger: *const c_char,
    /// phase10-B3 -- the route's budget (ms), take of the trigger to this
    /// output (`route-latency-runtime`). 0 = no route contract.
    pub route_max_latency_ms: u32,
    /// The route's supervised deadline (ms) from the take of the
    /// trigger (`route-deadline-runtime`, which calls the reaction hook). 0 =
    /// not supervised. A row baked before this field existed initialises it,
    /// and the two below, to 0.
    pub route_deadline_ms: u32,
    /// The reaction id handed to the hook (1-based, 0 = none).
    pub reaction_id: u16,
    /// `NROS_CPP_MECHANISM_EXECUTOR` (0) or
    /// `NROS_CPP_MECHANISM_TIMER` (1).
    pub mechanism: u8,
    /// Non-zero when `min_rate_tolerance_us` states the producing timer's
    /// release jitter. A row baked before these two fields existed
    /// initialises it to 0: its rate is then unverified and never judged.
    pub min_rate_tolerance_stated: u8,
    /// The `min_rate` tolerance, µs: the gap bound is `1 / min_rate` plus it,
    /// judged on every gap between publishes and on silence.
    pub min_rate_tolerance_us: u32,
}

/// One contracted subscriber row (`sub_endpoints.max_latency_ms` /
/// `max_outage_ms`, or a contract `deadline`), the C spelling of
/// `AgeMonitorSpec` minus the cell.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_age_row_t {
    /// Topic EXACTLY as the node passes it to `create_subscription`.
    pub topic: *const c_char,
    /// Endpoint ref, the violation report key.
    pub fqn: *const c_char,
    /// Declared one-hop latency bound, publish to take, ms. 0 = not judged
    /// at run time (none declared, or the link's clocks not comparable).
    pub max_latency_ms: u32,
    /// Declared outage bound, ms: the longest interval with no on-time take,
    /// from the subscription's creation. 0 = none.
    pub max_outage_ms: u32,
    /// The target's discovery allowance, ms, added to the first outage
    /// interval only. 0 = none.
    pub discovery_allowance_ms: u32,
    /// The contract's `deadline`, ms (0 = none). The executor
    /// judges it with the outage rule only where the backend cannot.
    pub deadline_ms: u32,
}

/// Bytes of caller storage ONE publisher row needs: its `PubMonitorCell` plus
/// its `MonitorSpec`, with the alignment step between the two regions. A
/// bound rather than the exact sum because the exact sum is target-dependent
/// (two fat pointers and a reference), and the entry is a C++ TU that cannot
/// ask. `nros_cpp_install_monitors` checks the real requirement against the
/// buffer it is handed and refuses a short one.
///
/// phase10-B3 -- 64 on a 32-bit target (the row needed 60 there), 128 on a
/// 64-bit host, where the route's trigger topic made the spec three fat
/// pointers. The supervised deadline, reaction id and
/// mechanism (7 B and padding) were added since: the row needs 68 on a 32-bit target, so 72
/// (8-aligned). The `min_rate` tolerance (8 B) makes it 76 there, so
/// 80; the host's 128 still holds it. Not exported by cbindgen (it cannot
/// spell the `if`): the header states the same expression with
/// `sizeof(void *)`, see `cbindgen.toml`.
// The `min_rate` tolerance is #6636.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_MONITOR_ROW_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    128
} else {
    80
};

/// Bytes of caller storage ONE age row needs (`SubMonitorCell` +
/// `AgeMonitorSpec`); same rule as [`NROS_CPP_MONITOR_ROW_STORAGE`].
///
/// 88 on a 64-bit host: a 56-byte spec beside a 28-byte cell rounded to 32
/// (the cell carries the latency bound and the creation instant since
/// ros-launch-manifest v0.3.48); 64 on a 32-bit target (28 + 36). Not exported by cbindgen (it
/// cannot spell the `if`): the header states the same expression with
/// `sizeof(void *)`, see `cbindgen.toml`.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_AGE_ROW_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    88
} else {
    64
};

#[cfg(feature = "rmw-cffi")]
const _: () = {
    use core::mem::{align_of, size_of};
    use nros::monitor::{AgeMonitorSpec, MonitorSpec, PubMonitorCell, SubMonitorCell};
    // The single-row layout is the tight one (one alignment step, not
    // amortised); `n` rows need at most `n * bound` once `n >= 2`.
    assert!(
        size_of::<PubMonitorCell>().next_multiple_of(align_of::<MonitorSpec>())
            + size_of::<MonitorSpec>()
            <= NROS_CPP_MONITOR_ROW_STORAGE
    );
    assert!(
        size_of::<SubMonitorCell>().next_multiple_of(align_of::<AgeMonitorSpec>())
            + size_of::<AgeMonitorSpec>()
            <= NROS_CPP_AGE_ROW_STORAGE
    );
    // The entry declares its buffers `alignas(8)`.
    assert!(align_of::<MonitorSpec>() <= 8 && align_of::<PubMonitorCell>() <= 8);
    assert!(align_of::<AgeMonitorSpec>() <= 8 && align_of::<SubMonitorCell>() <= 8);
};

/// Both tables of one install, so the call has one argument and a row added
/// later is a field appended here rather than a tenth parameter.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_monitor_tables_t {
    /// `n_rows` publisher rows, or NULL when `n_rows == 0`.
    pub rows: *const nros_cpp_monitor_row_t,
    pub n_rows: usize,
    /// At least `n_rows * NROS_CPP_MONITOR_ROW_STORAGE` bytes, 8-aligned,
    /// static (the executor keeps pointers into it for its whole life).
    pub row_storage: *mut c_void,
    pub row_storage_len: usize,
    /// `n_ages` age rows, or NULL when `n_ages == 0`.
    pub ages: *const nros_cpp_age_row_t,
    pub n_ages: usize,
    /// At least `n_ages * NROS_CPP_AGE_ROW_STORAGE` bytes, 8-aligned, static.
    pub age_storage: *mut c_void,
    pub age_storage_len: usize,
}

/// Carve `n` cells then `n` specs out of `storage`, returning the two region
/// pointers, or `None` when the buffer is too short or misaligned.
#[cfg(feature = "rmw-cffi")]
fn carve_monitor_storage<C, S>(
    storage: *mut c_void,
    len: usize,
    n: usize,
) -> Option<(*mut C, *mut S)> {
    use core::mem::{align_of, size_of};
    if storage.is_null() || !(storage as usize).is_multiple_of(align_of::<C>().max(align_of::<S>()))
    {
        return None;
    }
    let cells_bytes = size_of::<C>().checked_mul(n)?;
    let specs_at = cells_bytes.checked_next_multiple_of(align_of::<S>())?;
    let needed = specs_at.checked_add(size_of::<S>().checked_mul(n)?)?;
    if needed > len {
        return None;
    }
    let base = storage as *mut u8;
    Some((base as *mut C, unsafe { base.add(specs_at) } as *mut S))
}

// GitHub #7582.
/// Bytes of caller storage ONE requested-deadline row needs
/// (`nros::qos_deadline::QosDeadlineRow`): 64 on a 64-bit host, 40 on a
/// 32-bit target. Not exported by cbindgen (it cannot spell the `if`): the
/// header states the same expression with `sizeof(void *)`, see
/// `cbindgen.toml`.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_QOS_DEADLINE_ROW_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    64
} else {
    40
};

#[cfg(feature = "rmw-cffi")]
const _: () = {
    use core::mem::{align_of, size_of};
    use nros_node::qos_deadline::QosDeadlineRow;
    assert!(size_of::<QosDeadlineRow>() <= NROS_CPP_QOS_DEADLINE_ROW_STORAGE);
    // The entry declares its buffer 8-aligned.
    assert!(align_of::<QosDeadlineRow>() <= 8);
};

/// One subscription whose requested deadline the executor keeps, as the
/// image contract states it: the C spelling of
/// `nros::qos_deadline::QosDeadlineRow`.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_qos_deadline_row_t {
    /// The subscriber's node, fully qualified (`/ns/node`).
    pub node_fqn: *const c_char,
    /// The topic it subscribes to, fully resolved.
    pub topic: *const c_char,
    /// The reaction path's name on the node, for logs.
    pub reaction: *const c_char,
    /// The requested deadline, microseconds.
    pub deadline_us: u64,
    /// The reaction's id, what `nros_app_reaction_hook` receives when the
    /// subscriber states no handler of its own (1-based; 0 = none).
    pub reaction_id: u32,
}

/// Install the image contract's requested deadlines, before any subscription
/// is created: each subscription a row names keeps its deadline in the
/// executor, handled by the subscriber's `deadline_callback` (C++) or
/// `rclc_executor_add_subscription_deadline` handler (C), and otherwise by
/// `hook`, called with the row's reaction id, rule `qos-deadline-runtime`
/// and mechanism `NROS_CPP_MECHANISM_QOS`. `hook` may be NULL.
///
/// Process-wide, so every executor of the image reads the same rows; a second
/// install replaces the first.
///
/// # Safety
/// `rows` points at `n_rows` valid rows whose strings are NUL-terminated
/// UTF-8 and outlive the image (statics in the generated entry); `storage`
/// is at least `n_rows * NROS_CPP_QOS_DEADLINE_ROW_STORAGE` bytes, 8-aligned
/// and static. `hook` and `ctx` outlive the image.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_install_qos_deadlines(
    rows: *const nros_cpp_qos_deadline_row_t,
    n_rows: usize,
    storage: *mut c_void,
    storage_len: usize,
    hook: nros_cpp_reaction_hook_t,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    use nros_node::qos_deadline::QosDeadlineRow;
    if n_rows == 0 {
        nros_node::qos_deadline::set_qos_deadline_rows(&[]);
        return NROS_CPP_RET_OK;
    }
    let needed = core::mem::size_of::<QosDeadlineRow>().checked_mul(n_rows);
    if rows.is_null()
        || storage.is_null()
        || !(storage as usize).is_multiple_of(core::mem::align_of::<QosDeadlineRow>())
        || needed.is_none_or(|n| n > storage_len)
    {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let out = storage as *mut QosDeadlineRow;
    for i in 0..n_rows {
        // SAFETY: `rows` holds `n_rows` rows (this fn's contract).
        let r = unsafe { &*rows.add(i) };
        // SAFETY: NUL-terminated statics (this fn's contract), so `'static`.
        let (Some(node_fqn), Some(topic)) = (unsafe { cstr_to_str(r.node_fqn) }, unsafe {
            cstr_to_str(r.topic)
        }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let reaction = unsafe { cstr_to_str(r.reaction) }.unwrap_or("");
        // SAFETY: `storage` holds `n_rows` rows, checked above.
        unsafe {
            out.add(i).write(QosDeadlineRow {
                node_fqn,
                topic,
                reaction,
                deadline_us: r.deadline_us,
                reaction_id: r.reaction_id,
            })
        };
    }
    // SAFETY: the rows just written live in static storage.
    nros_node::qos_deadline::set_qos_deadline_rows(unsafe {
        core::slice::from_raw_parts(out, n_rows)
    });
    // SAFETY: the two event structs have one layout (asserted at
    // `nros_cpp_reaction_event_t`).
    let hook = hook.map(|f| unsafe {
        core::mem::transmute::<
            unsafe extern "C" fn(*const nros_cpp_reaction_event_t, *mut c_void),
            nros_node::executor::monitor::ReactionHookFn,
        >(f)
    });
    nros_node::qos_deadline::set_qos_deadline_hook(hook.map(|f| (f, ctx)));
    NROS_CPP_RET_OK
}

/// Install the baked contract-monitor tables on this executor, the C++ mirror
/// of the Rust entry's `set_monitor_table` + `set_age_table`. Call from the
/// entry's setup BEFORE any node is created: `nros_cpp_publisher_create`
/// attaches each contracted endpoint's cell by exact topic match at create
/// time, so a table installed later monitors nothing.
///
/// Rows beyond the executor's `MAX_MONITORS` (rate/latency) or
/// `MAX_AGE_MONITORS` (age) are REFUSED (`NROS_CPP_RET_FULL`) rather than
/// truncated: the executor checks only the first `MAX_MONITORS` specs of a
/// table, and an image that boots with six of its fourteen contracts silently
/// unwatched is the class of failure this table exists to remove. The refusal
/// logs the knob to raise, `NROS_EXECUTOR_MAX_MONITORS` or
/// `NROS_EXECUTOR_MAX_AGE_MONITORS`; both derive from the contract's row
/// counts when nothing states them. A short or misaligned
/// storage buffer is refused the same way.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `tables`
/// must point at a valid `nros_cpp_monitor_tables_t` whose row arrays, string
/// pointers and storage buffers all outlive the executor (statics in the
/// generated entry). Each `topic` / `fqn` must be NUL-terminated UTF-8.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_install_monitors(
    handle: *mut c_void,
    tables: *const nros_cpp_monitor_tables_t,
) -> nros_cpp_ret_t {
    let rc = unsafe { install_monitor_tables(handle, tables) };
    if rc != NROS_CPP_RET_OK {
        return rc;
    }
    // Issue 1635 — a contracted image REPORTS. Before this the ring was
    // drained by nothing a generated entry contained, so a violation reached
    // the log (issue 0514's floor) and never `/diagnostics`. Arming here
    // rather than in the templates covers both packs and every board's spin
    // loop at once: the executor drains into the sink from `spin_once`.
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(t) = (unsafe { tables.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if t.n_rows == 0 && t.n_ages == 0 {
        return NROS_CPP_RET_OK;
    }
    diag::arm(&mut ctx)
}

/// The table half of [`nros_cpp_install_monitors`], unchanged.
///
/// # Safety
/// As [`nros_cpp_install_monitors`].
#[cfg(feature = "rmw-cffi")]
unsafe fn install_monitor_tables(
    handle: *mut c_void,
    tables: *const nros_cpp_monitor_tables_t,
) -> nros_cpp_ret_t {
    use nros::monitor::{AgeMonitorSpec, MonitorSpec, PubMonitorCell, SubMonitorCell};
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(t) = (unsafe { tables.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // phase-496 W1 (issue 1471) -- NAME THE KNOB. Each table has its own
    // (`NROS_EXECUTOR_MAX_MONITORS` / `NROS_EXECUTOR_MAX_AGE_MONITORS`), derived
    // from the contract's row counts when nothing states them, so a refusal
    // here means a stated value below the contract or a table built by hand.
    // The text is `MonitorTableFull`'s own Display, written once.
    if let Err(full) = nros_node::executor::monitor::check_table_capacity(t.n_rows, t.n_ages) {
        cpp_diag!("install_monitors: {}", full);
        return NROS_CPP_RET_FULL;
    }
    // `'static` is the caller's contract (see Safety); the executor keeps
    // these `&str`s for its whole life exactly as it keeps a Rust entry's.
    let static_str = |p: *const c_char| -> Option<&'static str> { unsafe { cstr_to_str(p) } };

    let pub_table: &'static [MonitorSpec] = if t.n_rows == 0 {
        &[]
    } else {
        if t.rows.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let Some((cells, specs)) = carve_monitor_storage::<PubMonitorCell, MonitorSpec>(
            t.row_storage,
            t.row_storage_len,
            t.n_rows,
        ) else {
            return NROS_CPP_RET_FULL;
        };
        let rows = unsafe { core::slice::from_raw_parts(t.rows, t.n_rows) };
        for (i, row) in rows.iter().enumerate() {
            let (Some(topic), Some(fqn)) = (static_str(row.topic), static_str(row.fqn)) else {
                return NROS_CPP_RET_INVALID_ARGUMENT;
            };
            // phase10-B3 -- NULL is "no route".
            let route_trigger = if row.route_trigger.is_null() {
                ""
            } else {
                match static_str(row.route_trigger) {
                    Some(t) => t,
                    None => return NROS_CPP_RET_INVALID_ARGUMENT,
                }
            };
            unsafe {
                let cell = cells.add(i);
                core::ptr::write(cell, PubMonitorCell::new());
                core::ptr::write(
                    specs.add(i),
                    MonitorSpec {
                        topic,
                        fqn,
                        min_rate_hz_milli: row.min_rate_hz_milli,
                        min_rate_tolerance_us: (row.min_rate_tolerance_stated != 0)
                            .then_some(row.min_rate_tolerance_us),
                        max_latency_ms: row.max_latency_ms,
                        route_trigger,
                        route_max_latency_ms: row.route_max_latency_ms,
                        route_deadline_ms: row.route_deadline_ms,
                        reaction_id: row.reaction_id,
                        mechanism: row.mechanism,
                        cell: &*cell,
                    },
                );
            }
        }
        unsafe { core::slice::from_raw_parts(specs, t.n_rows) }
    };

    let age_table: &'static [AgeMonitorSpec] = if t.n_ages == 0 {
        &[]
    } else {
        if t.ages.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let Some((cells, specs)) = carve_monitor_storage::<SubMonitorCell, AgeMonitorSpec>(
            t.age_storage,
            t.age_storage_len,
            t.n_ages,
        ) else {
            return NROS_CPP_RET_FULL;
        };
        let rows = unsafe { core::slice::from_raw_parts(t.ages, t.n_ages) };
        for (i, row) in rows.iter().enumerate() {
            let (Some(topic), Some(fqn)) = (static_str(row.topic), static_str(row.fqn)) else {
                return NROS_CPP_RET_INVALID_ARGUMENT;
            };
            unsafe {
                let cell = cells.add(i);
                core::ptr::write(cell, SubMonitorCell::new());
                core::ptr::write(
                    specs.add(i),
                    AgeMonitorSpec {
                        topic,
                        fqn,
                        max_latency_ms: row.max_latency_ms,
                        max_outage_ms: row.max_outage_ms,
                        discovery_allowance_ms: row.discovery_allowance_ms,
                        deadline_ms: row.deadline_ms,
                        cell: &*cell,
                    },
                );
            }
        }
        unsafe { core::slice::from_raw_parts(specs, t.n_ages) }
    };

    ctx.executor.set_monitor_table(pub_table);
    ctx.executor.set_age_table(age_table);
    NROS_CPP_RET_OK
}

// ---------------------------------------------------------------------------
// phase-462 W3b -- the hazard observer's table, the C/C++ spelling of the Rust
// entry's `set_hazard_table`. The generated entry bakes one row per hazard its
// monitor tables observe, the monitors and their members as plain arrays, and
// one storage buffer the install carves the runtime's `HazardCell`s,
// `HazardSpec`s, `HazardMonitorSpec`s and `HazardMonitorRef`s out of -- the same shape as the
// monitor rows above, for the same reason (the entry is a C/C++ TU and cannot
// declare a Rust `static`).
// ---------------------------------------------------------------------------

/// A guard member that names an AGE row (`nros_cpp_hazard_member_t::kind`).
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_MEMBER_AGE: u8 = 0;
/// A guard member that names a RATE row.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_MEMBER_RATE: u8 = 1;
/// `nros_cpp_hazard_row_t::sink` when the hazard's reaction states no
/// `safe_state` publisher this image monitors.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_NO_SINK: u16 = u16::MAX;

/// One guard member: an index into the age or the rate table the same
/// executor's `nros_cpp_install_monitors` installed.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_hazard_member_t {
    /// `NROS_CPP_HAZARD_MEMBER_AGE` or `NROS_CPP_HAZARD_MEMBER_RATE`.
    pub kind: u8,
    /// The row's index in that table.
    pub row: u16,
}

/// One guard: a topic, or a redundant set that faults only when every member
/// has (`all_of` non-zero).
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_hazard_monitor_t {
    pub all_of: u8,
    /// `n_members` members, static.
    pub members: *const nros_cpp_hazard_member_t,
    pub n_members: usize,
}

/// One contracted hazard, the C spelling of `HazardSpec` minus its cell.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_hazard_row_t {
    /// The hazard's contract key, the report key; NUL-terminated UTF-8 with
    /// static lifetime (a literal in the entry).
    pub key: *const c_char,
    /// Declared `ftti_ms`; 0 = none.
    pub ftti_ms: u32,
    /// The reacting path's `safe_state.settle_ms`; 0 = none.
    pub settle_ms: u32,
    /// `n_monitors` monitors, static.
    pub monitors: *const nros_cpp_hazard_monitor_t,
    pub n_monitors: usize,
    /// Rate-table row of the `safe_state` publisher, or
    /// `NROS_CPP_HAZARD_NO_SINK`.
    pub sink: u16,
    /// The id `nros_app_reaction_hook` receives when the
    /// hazard is detected (the reacting path's, in the model's one reaction id
    /// space); 0 = no safe-state entry to start.
    pub reaction_id: u16,
    /// `n_rungs` rungs of the hazard's ladder,
    /// top first, static; NULL with 0 when no rung route is monitored, which
    /// is also what an entry generated before these fields reads as.
    pub rungs: *const nros_cpp_hazard_rung_t,
    pub n_rungs: usize,
}

/// `nros_cpp_hazard_rung_t::mode` for a rung that is not a contract mode.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_NO_MODE: u16 = u16::MAX;

/// One rung of a hazard's ladder: the C spelling
/// of `RungSpec`. The executor judges the ACTIVE rung's route
/// (`hazard-route-runtime`): the top rung, or the rung whose mode the executor
/// is in when the fault comes or falls to while it holds.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_hazard_rung_t {
    /// The baked mode id the rung is, or `NROS_CPP_HAZARD_NO_MODE`.
    pub mode: u16,
    /// Rate-table row of a publisher on the rung's output, or
    /// `NROS_CPP_HAZARD_NO_SINK`.
    pub output_row: u16,
    /// The rung's route, ms (`rungs[].route_ms`, rounded up); 0 = not judged.
    pub route_ms: u32,
    /// 0 rung, 1 window, 2 floor.
    pub role: u8,
    /// `n_starts_at` guard members of the rung's `starts_at` node: its route
    /// clock starts at their detection. NULL with 0: the clock starts when
    /// the rung becomes active.
    pub starts_at: *const nros_cpp_hazard_member_t,
    pub n_starts_at: usize,
    /// The level's name as the model spells it, which
    /// `hazard-level-runtime` reports when the ladder is on this rung;
    /// NUL-terminated UTF-8 with static lifetime (a literal in the entry).
    /// NULL reads as an empty name, which is also what an entry generated
    /// before this field reads as.
    pub level: *const c_char,
}

/// One install: the rows, and one static 8-aligned buffer of at least
/// `n_rows * NROS_CPP_HAZARD_ROW_STORAGE + n_monitors_total *
/// NROS_CPP_HAZARD_MONITOR_STORAGE + n_members_total *
/// NROS_CPP_HAZARD_MEMBER_STORAGE` bytes.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_hazard_table_t {
    pub rows: *const nros_cpp_hazard_row_t,
    pub n_rows: usize,
    pub storage: *mut c_void,
    pub storage_len: usize,
}

/// Bytes of caller storage ONE hazard row needs (`HazardCell` + `HazardSpec`),
/// a bound for the reason [`NROS_CPP_MONITOR_ROW_STORAGE`] is one: 112 on a
/// 64-bit host, 80 on a 32-bit target (the rung
/// tracking's five cell words and the rung slice). Stated in the header with
/// `sizeof(void *)`, see `cbindgen.toml`.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_ROW_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    112
} else {
    80
};
/// Bytes of caller storage ONE rung needs
/// (`RungSpec`): 48 on a 64-bit host, 32 on a 32-bit target (with
/// the level's name). Its `starts_at` members count toward
/// `NROS_CPP_HAZARD_MEMBER_STORAGE`.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_RUNG_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    48
} else {
    32
};
/// Bytes of caller storage ONE guard needs (`HazardMonitorSpec`).
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_MONITOR_STORAGE: usize = 24;
/// Bytes of caller storage ONE guard member needs (`HazardMonitorRef`).
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_HAZARD_MEMBER_STORAGE: usize = 4;

#[cfg(feature = "rmw-cffi")]
const _: () = {
    use core::mem::{align_of, size_of};
    use nros::monitor::{HazardCell, HazardMonitorRef, HazardMonitorSpec, HazardSpec, RungSpec};
    // Cells, then specs, then monitors, then rungs, then members: each region
    // starts at its type's alignment, and the bounds below leave room for
    // every step.
    assert!(
        size_of::<HazardCell>().next_multiple_of(align_of::<HazardSpec>())
            + size_of::<HazardSpec>()
            <= NROS_CPP_HAZARD_ROW_STORAGE
    );
    assert!(size_of::<HazardMonitorSpec>() <= NROS_CPP_HAZARD_MONITOR_STORAGE);
    assert!(size_of::<RungSpec>() <= NROS_CPP_HAZARD_RUNG_STORAGE);
    assert!(size_of::<HazardMonitorSpec>().is_multiple_of(align_of::<RungSpec>()));
    assert!(size_of::<RungSpec>().is_multiple_of(align_of::<HazardMonitorRef>()));
    assert!(align_of::<RungSpec>() <= 8);
    assert!(size_of::<HazardMonitorRef>() <= NROS_CPP_HAZARD_MEMBER_STORAGE);
    assert!(size_of::<HazardSpec>().is_multiple_of(align_of::<HazardMonitorSpec>()));
    assert!(size_of::<HazardMonitorSpec>().is_multiple_of(align_of::<HazardMonitorRef>()));
    assert!(align_of::<HazardSpec>() <= 8 && align_of::<HazardCell>() <= 8);
    assert!(align_of::<HazardMonitorSpec>() <= 8 && align_of::<HazardMonitorRef>() <= 8);
};

/// Install the baked hazard table on this executor, after
/// `nros_cpp_install_monitors` (each guard member indexes one of the two
/// tables that call installed). The observer then reports `hazard-detected`,
/// `hazard-reaction` and `hazard-recovered` on the violation drain and
/// through the `/diagnostics` reporter the monitor install armed.
///
/// A short or misaligned buffer is refused (`NROS_CPP_RET_FULL`), as is a
/// member whose `kind` is neither table (`NROS_CPP_RET_INVALID_ARGUMENT`).
/// `n_rows == 0` installs an empty table.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `table`
/// must point at a valid `nros_cpp_hazard_table_t` whose rows, guard and
/// member arrays, key strings and storage all outlive the executor (statics
/// in the generated entry). Each `key`, and each rung `level` that is not NULL, must be
/// NUL-terminated UTF-8.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_install_hazards(
    handle: *mut c_void,
    table: *const nros_cpp_hazard_table_t,
) -> nros_cpp_ret_t {
    use nros::monitor::{
        HazardCell, HazardMonitorRef, HazardMonitorSpec, HazardSpec, NO_SINK, RungSpec,
    };
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(t) = (unsafe { table.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if t.n_rows == 0 {
        ctx.executor.set_hazard_table(&[]);
        return NROS_CPP_RET_OK;
    }
    if t.rows.is_null() || t.storage.is_null() || !(t.storage as usize).is_multiple_of(8) {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let rows = unsafe { core::slice::from_raw_parts(t.rows, t.n_rows) };
    let mut n_monitors = 0usize;
    let mut n_members = 0usize;
    let mut n_rungs = 0usize;
    for r in rows {
        if (r.n_monitors > 0 && r.monitors.is_null()) || (r.n_rungs > 0 && r.rungs.is_null()) {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let monitors = if r.n_monitors == 0 {
            &[][..]
        } else {
            unsafe { core::slice::from_raw_parts(r.monitors, r.n_monitors) }
        };
        n_monitors += monitors.len();
        for g in monitors {
            if g.n_members > 0 && g.members.is_null() {
                return NROS_CPP_RET_INVALID_ARGUMENT;
            }
            n_members += g.n_members;
        }
        let rungs = if r.n_rungs == 0 {
            &[][..]
        } else {
            unsafe { core::slice::from_raw_parts(r.rungs, r.n_rungs) }
        };
        n_rungs += rungs.len();
        for g in rungs {
            if g.n_starts_at > 0 && g.starts_at.is_null() {
                return NROS_CPP_RET_INVALID_ARGUMENT;
            }
            n_members += g.n_starts_at;
        }
    }
    // The five regions, each at its own alignment.
    use core::mem::{align_of, size_of};
    let n = t.n_rows;
    let specs_at = (size_of::<HazardCell>() * n).next_multiple_of(align_of::<HazardSpec>());
    let guards_at =
        (specs_at + size_of::<HazardSpec>() * n).next_multiple_of(align_of::<HazardMonitorSpec>());
    let rungs_at = (guards_at + size_of::<HazardMonitorSpec>() * n_monitors)
        .next_multiple_of(align_of::<RungSpec>());
    let members_at = (rungs_at + size_of::<RungSpec>() * n_rungs)
        .next_multiple_of(align_of::<HazardMonitorRef>());
    let needed = members_at + size_of::<HazardMonitorRef>() * n_members;
    if needed > t.storage_len {
        cpp_diag!(
            "install_hazards: storage holds {} bytes, the table needs {}",
            t.storage_len,
            needed
        );
        return NROS_CPP_RET_FULL;
    }
    let base = t.storage as *mut u8;
    let cells = base as *mut HazardCell;
    let specs = unsafe { base.add(specs_at) } as *mut HazardSpec;
    let guard_slots = unsafe { base.add(guards_at) } as *mut HazardMonitorSpec;
    let rung_slots = unsafe { base.add(rungs_at) } as *mut RungSpec;
    let member_slots = unsafe { base.add(members_at) } as *mut HazardMonitorRef;

    let mut g_next = 0usize;
    let mut r_next = 0usize;
    let mut m_next = 0usize;
    // Copies `members` into the member region; `'static` is the caller's
    // contract (see Safety).
    let mut put_members =
        |members: &[nros_cpp_hazard_member_t]| -> Option<&'static [HazardMonitorRef]> {
            let m_first = m_next;
            for m in members {
                let member = match m.kind {
                    NROS_CPP_HAZARD_MEMBER_AGE => HazardMonitorRef::Age(m.row),
                    NROS_CPP_HAZARD_MEMBER_RATE => HazardMonitorRef::Rate(m.row),
                    _ => return None,
                };
                unsafe { core::ptr::write(member_slots.add(m_next), member) };
                m_next += 1;
            }
            Some(unsafe { core::slice::from_raw_parts(member_slots.add(m_first), members.len()) })
        };
    for (i, r) in rows.iter().enumerate() {
        // `'static` is the caller's contract (see Safety).
        let Some(key) = (unsafe { cstr_to_str(r.key) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let monitors = if r.n_monitors == 0 {
            &[][..]
        } else {
            unsafe { core::slice::from_raw_parts(r.monitors, r.n_monitors) }
        };
        let g_first = g_next;
        for g in monitors {
            let members = if g.n_members == 0 {
                &[][..]
            } else {
                unsafe { core::slice::from_raw_parts(g.members, g.n_members) }
            };
            let Some(members) = put_members(members) else {
                return NROS_CPP_RET_INVALID_ARGUMENT;
            };
            unsafe {
                core::ptr::write(
                    guard_slots.add(g_next),
                    HazardMonitorSpec {
                        all_of: g.all_of != 0,
                        members,
                    },
                )
            };
            g_next += 1;
        }
        let guard_table: &'static [HazardMonitorSpec] =
            unsafe { core::slice::from_raw_parts(guard_slots.add(g_first), monitors.len()) };
        let rungs = if r.n_rungs == 0 {
            &[][..]
        } else {
            unsafe { core::slice::from_raw_parts(r.rungs, r.n_rungs) }
        };
        let r_first = r_next;
        for g in rungs {
            let starts = if g.n_starts_at == 0 {
                &[][..]
            } else {
                unsafe { core::slice::from_raw_parts(g.starts_at, g.n_starts_at) }
            };
            let Some(starts_at) = put_members(starts) else {
                return NROS_CPP_RET_INVALID_ARGUMENT;
            };
            // `'static` is the caller's contract (see Safety); NULL is "".
            let level = if g.level.is_null() {
                ""
            } else {
                match unsafe { cstr_to_str(g.level) } {
                    Some(l) => l,
                    None => return NROS_CPP_RET_INVALID_ARGUMENT,
                }
            };
            unsafe {
                core::ptr::write(
                    rung_slots.add(r_next),
                    RungSpec {
                        mode: g.mode,
                        output_row: g.output_row,
                        route_ms: g.route_ms,
                        role: g.role,
                        level,
                        starts_at,
                    },
                )
            };
            r_next += 1;
        }
        let rung_table: &'static [RungSpec] =
            unsafe { core::slice::from_raw_parts(rung_slots.add(r_first), rungs.len()) };
        unsafe {
            let cell = cells.add(i);
            core::ptr::write(cell, HazardCell::new());
            core::ptr::write(
                specs.add(i),
                HazardSpec {
                    key,
                    ftti_ms: r.ftti_ms,
                    settle_ms: r.settle_ms,
                    monitors: guard_table,
                    sink: if r.sink == NROS_CPP_HAZARD_NO_SINK {
                        NO_SINK
                    } else {
                        r.sink
                    },
                    reaction_id: r.reaction_id,
                    rungs: rung_table,
                    cell: &*cell,
                },
            );
        }
    }
    let table: &'static [HazardSpec] = unsafe { core::slice::from_raw_parts(specs, n) };
    ctx.executor.set_hazard_table(table);
    NROS_CPP_RET_OK
}

// GitHub #7749.
/// Bytes of caller storage ONE miss-window row needs (`MissWindowCell` plus
/// `MissWindowSpec`), a bound for the reason [`NROS_CPP_MONITOR_ROW_STORAGE`]
/// is one: 112 on a 64-bit host, 80 on a 32-bit target.
/// `nros_cpp_install_miss_windows` checks the real requirement and refuses a
/// short buffer. Stated in the header with `sizeof(void *)`, see
/// `cbindgen.toml`.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_MISS_WINDOW_ROW_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    112
} else {
    80
};

#[cfg(feature = "rmw-cffi")]
const _: () = {
    use core::mem::{align_of, size_of};
    use nros::monitor::{MissWindowCell, MissWindowSpec};
    // The cells region, padded to the specs' alignment, then the specs.
    assert!(
        size_of::<MissWindowCell>().next_multiple_of(align_of::<MissWindowSpec>())
            + size_of::<MissWindowSpec>()
            <= NROS_CPP_MISS_WINDOW_ROW_STORAGE
    );
    // The entry declares its buffer 8-aligned.
    assert!(align_of::<MissWindowCell>() <= 8 && align_of::<MissWindowSpec>() <= 8);
};

/// One weakly-hard callback's miss window, the C spelling of
/// `nros::monitor::MissWindowSpec`: at most `window_misses` misses in any
/// `window_jobs` consecutive jobs, and at most `consecutive` misses in a row.
/// Each job is judged against `deadline_us`, measured from its release; the
/// report is the contract-monitor drain's (`miss-window-runtime`,
/// `miss-consecutive-runtime`), and nothing else is done about it.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_miss_window_row_t {
    /// The callback's ref, as the model names it; the reports' endpoint.
    pub callback: *const c_char,
    /// The subscription the row judges, by its topic EXACTLY as the node
    /// passes it to the create call; NULL when the row judges a timer.
    pub topic: *const c_char,
    /// The timer the row judges, by its period in microseconds; read only
    /// when `topic` is NULL.
    pub timer_period_us: u64,
    /// The deadline a job is judged against, microseconds (not 0).
    pub deadline_us: u32,
    /// `m`: at most this many misses in any `window_jobs` jobs.
    pub window_misses: u32,
    /// `K`: the window, 1 to 64 jobs; 0 = the row states no window rule.
    pub window_jobs: u32,
    /// `c`: at most this many consecutive misses; read only when
    /// `has_consecutive` is not 0.
    pub consecutive: u32,
    /// Whether the row states a consecutive rule.
    pub has_consecutive: u8,
}

/// One install: the rows, and one static 8-aligned buffer of at least
/// `n_rows * NROS_CPP_MISS_WINDOW_ROW_STORAGE` bytes.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_miss_window_table_t {
    pub rows: *const nros_cpp_miss_window_row_t,
    pub n_rows: usize,
    pub storage: *mut c_void,
    pub storage_len: usize,
}

/// Install the baked miss-window table on this executor, before any node
/// exists (a row binds the subscription or timer that registers after it).
/// The executor then judges every job of each row's callback against its
/// deadline and reports an exceeded window or run on the violation drain and
/// through the `/diagnostics` reporter `nros_cpp_install_monitors` armed.
///
/// A short or misaligned buffer is refused (`NROS_CPP_RET_FULL`); a row the
/// executor cannot judge (no deadline, no rule, or a window outside 1 to 64
/// jobs) is refused (`NROS_CPP_RET_INVALID_ARGUMENT`), naming it in the log.
/// `n_rows == 0` installs an empty table.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `table`
/// must point at a valid `nros_cpp_miss_window_table_t` whose rows, strings
/// and storage all outlive the executor (statics in the generated entry).
/// Each `callback`, and each `topic` that is not NULL, must be NUL-terminated
/// UTF-8.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_install_miss_windows(
    handle: *mut c_void,
    table: *const nros_cpp_miss_window_table_t,
) -> nros_cpp_ret_t {
    use nros::monitor::{MissTrigger, MissWindowCell, MissWindowSpec};
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(t) = (unsafe { table.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if t.n_rows == 0 {
        return match ctx.executor.set_miss_window_table(&[]) {
            Ok(()) => NROS_CPP_RET_OK,
            Err(_) => NROS_CPP_RET_INVALID_ARGUMENT,
        };
    }
    if t.rows.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some((cells, specs)) =
        carve_monitor_storage::<MissWindowCell, MissWindowSpec>(t.storage, t.storage_len, t.n_rows)
    else {
        cpp_diag!(
            "install_miss_windows: storage of {} bytes cannot hold {} rows",
            t.storage_len,
            t.n_rows
        );
        return NROS_CPP_RET_FULL;
    };
    let rows = unsafe { core::slice::from_raw_parts(t.rows, t.n_rows) };
    for (i, r) in rows.iter().enumerate() {
        // `'static` is the caller's contract (see Safety).
        let Some(callback) = (unsafe { cstr_to_str(r.callback) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let trigger = if r.topic.is_null() {
            MissTrigger::TimerPeriodUs(r.timer_period_us)
        } else {
            match unsafe { cstr_to_str(r.topic) } {
                Some(topic) => MissTrigger::Topic(topic),
                None => return NROS_CPP_RET_INVALID_ARGUMENT,
            }
        };
        // SAFETY: `carve_monitor_storage` checked both regions fit and are
        // aligned; each slot is written once, before the executor reads it.
        let cell: &'static MissWindowCell = unsafe {
            core::ptr::write(cells.add(i), MissWindowCell::new());
            &*cells.add(i)
        };
        unsafe {
            core::ptr::write(
                specs.add(i),
                MissWindowSpec {
                    callback,
                    trigger,
                    deadline_us: r.deadline_us,
                    in_window: (r.window_jobs != 0).then_some((r.window_misses, r.window_jobs)),
                    consecutive: (r.has_consecutive != 0).then_some(r.consecutive),
                    cell,
                },
            )
        };
    }
    // SAFETY: every spec slot was written above; the storage is static (see
    // Safety), so the slice is too.
    let table: &'static [MissWindowSpec] = unsafe { core::slice::from_raw_parts(specs, t.n_rows) };
    match ctx.executor.set_miss_window_table(table) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(refused) => {
            cpp_diag!("install_miss_windows: {}", refused);
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
}

/// One rate/latency row of a contract MODE: the numbers that
/// differ from the base row at the same index. Every other field (topic,
/// endpoint, route trigger, reaction, mechanism, cell) is the base row's.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_mode_row_t {
    pub min_rate_hz_milli: u32,
    pub max_latency_ms: u32,
    pub route_max_latency_ms: u32,
    pub route_deadline_ms: u32,
}

/// One sub row of a contract mode: its `max_latency_ms` and `max_outage_ms`
/// (a mode with no path publishing the topic states 0: nothing accrues).
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_mode_age_row_t {
    pub max_latency_ms: u32,
    pub max_outage_ms: u32,
}

/// One contract mode: exactly as many rows (and ages) as the
/// base tables `nros_cpp_install_monitors` installed, in the same order -- or
/// `rows` NULL with `n_rows` 0 (likewise `ages`) to judge by the base table
/// itself, for a mode whose numbers are the base's.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_mode_t {
    pub rows: *const nros_cpp_mode_row_t,
    pub n_rows: usize,
    pub ages: *const nros_cpp_mode_age_row_t,
    pub n_ages: usize,
    /// The sched-context deadlines this mode moves: as many
    /// as the tables' `n_base_deadlines`, naming the same contexts in the
    /// same order. NULL when none.
    pub deadlines: *const nros_cpp_mode_deadline_t,
    pub n_deadlines: usize,
    /// How long entering this mode may take, ms (its
    /// reaction path's `max_latency`); 0 = none.
    pub switch_budget_ms: u32,
    /// That reaction path's key, static, or NULL.
    pub reaction: *const c_char,
}

/// One sched-context deadline a mode moves, the C spelling of
/// `nros::monitor::ModeDeadline`. `sc` is the context's id on the executor,
/// or -- when the tables pass `sc_ids` -- an index into `sc_ids`.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_mode_deadline_t {
    pub sc: u8,
    pub deadline_us: u32,
}

/// The modes `nros_cpp_install_modes` installs: mode id `i`
/// is `modes[i - 1]` (0 is the base). `storage` is static, 8-aligned, and at
/// least `(n_modes + 1) * (NROS_CPP_MODE_TABLE_STORAGE + n_base_deadlines *
/// NROS_CPP_MODE_DEADLINE_STORAGE) + n_row_modes * n_rows *
/// NROS_CPP_MODE_ROW_STORAGE + n_age_modes * n_ages * NROS_CPP_MODE_AGE_STORAGE`
/// bytes, where n_row_modes / n_age_modes count the modes with rows (ages)
/// of their own; a mode that aliases the base costs only its table.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_mode_tables_t {
    pub modes: *const nros_cpp_mode_t,
    pub n_modes: usize,
    pub storage: *mut c_void,
    pub storage_len: usize,
    /// The base's deadlines for the contexts the modes move,
    /// restored when the base is entered again. NULL when none.
    pub base_deadlines: *const nros_cpp_mode_deadline_t,
    pub n_base_deadlines: usize,
    /// When non-NULL, each row's `sc` indexes this array of
    /// context ids (the entry's `nros_cpp_create_sched_context_from_policy`
    /// results, by sched task); NULL means `sc` IS the id.
    pub sc_ids: *const u8,
    pub n_sc_ids: usize,
}

/// Bytes of caller storage one mode's tables need (`ModeTables`): 72 on a
/// 64-bit host, 40 on a 32-bit target (with the deadline rows,
/// the switch budget and the reaction key). Stated in the header with
/// `sizeof(void *)`, see `cbindgen.toml`.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_MODE_TABLE_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    72
} else {
    40
};
/// Bytes of caller storage one deadline row of one mode
/// needs (`ModeDeadline`).
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_MODE_DEADLINE_STORAGE: usize = 8;
/// Bytes of caller storage one mode's rate/latency row needs (`MonitorSpec`).
/// 88 on a 64-bit host and 56 on a 32-bit target since the spec's
/// `min_rate_tolerance_us`.
// #6636.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_MODE_ROW_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    88
} else {
    56
};
/// Bytes of caller storage one mode's age row needs (`AgeMonitorSpec`).
/// 36 on a 32-bit target (two fat pointers, four `u32` -- `max_latency_ms`,
/// `max_outage_ms`, `discovery_allowance_ms`, `deadline_ms` -- and the cell
/// reference); 56 on a 64-bit host.
// #6880.
#[cfg(feature = "rmw-cffi")]
pub const NROS_CPP_MODE_AGE_STORAGE: usize = if core::mem::size_of::<usize>() == 8 {
    56
} else {
    36
};

#[cfg(feature = "rmw-cffi")]
const _: () = {
    use core::mem::{align_of, size_of};
    use nros::monitor::{AgeMonitorSpec, ModeTables, MonitorSpec};
    // The table pairs, then each mode's rate specs, then its age specs: every
    // region is pointer-aligned and every size a multiple of that alignment,
    // so the regions abut.
    assert!(size_of::<ModeTables>() <= NROS_CPP_MODE_TABLE_STORAGE);
    assert!(size_of::<MonitorSpec>() <= NROS_CPP_MODE_ROW_STORAGE);
    assert!(size_of::<AgeMonitorSpec>() <= NROS_CPP_MODE_AGE_STORAGE);
    assert!(size_of::<ModeTables>().is_multiple_of(align_of::<MonitorSpec>()));
    assert!(size_of::<MonitorSpec>().is_multiple_of(align_of::<AgeMonitorSpec>()));
    assert!(size_of::<AgeMonitorSpec>().is_multiple_of(align_of::<MonitorSpec>()));
    assert!(align_of::<ModeTables>() <= 8 && align_of::<MonitorSpec>() <= 8);
    assert!(align_of::<AgeMonitorSpec>() <= 8);
    // phase-462 W4c -- the deadline rows go last, so their 4-byte alignment
    // follows any region; the C row is the Rust row.
    assert!(size_of::<nros::monitor::ModeDeadline>() <= NROS_CPP_MODE_DEADLINE_STORAGE);
    assert!(size_of::<nros_cpp_mode_deadline_t>() == size_of::<nros::monitor::ModeDeadline>());
};

/// Install the contract's MODE variants of the two monitor
/// tables on this executor, after `nros_cpp_install_monitors`. Each mode's
/// specs are the base specs with the mode's numbers: the same topics,
/// endpoints and cells, so every binding and hazard row index survives a
/// switch. `nros_cpp_request_mode` then switches every executor at its next
/// spin.
///
/// A mode whose `rows` is NULL with `n_rows == 0` judges by the BASE rate
/// table itself (no copy, no storage), and likewise for `ages`: the entry
/// bakes that for a mode whose numbers equal the base's. Its switch budget,
/// reaction and deadlines still apply when it is entered.
///
/// Refused: a mode whose row counts are neither the base's nor an alias
/// (`NROS_CPP_RET_INVALID_ARGUMENT`), and a short or misaligned buffer
/// (`NROS_CPP_RET_FULL`). `n_modes == 0` installs nothing.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `tables`
/// must point at a valid `nros_cpp_mode_tables_t` whose arrays and storage
/// outlive the executor (statics in the generated entry).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_install_modes(
    handle: *mut c_void,
    tables: *const nros_cpp_mode_tables_t,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(t) = (unsafe { tables.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if t.n_modes == 0 {
        return NROS_CPP_RET_OK;
    }
    let base_rows = ctx.executor.monitor_table();
    let base_ages = ctx.executor.age_table();
    // SAFETY: forwarded from this function's contract.
    let all = match unsafe { carve_mode_tables(base_rows, base_ages, t) } {
        Ok(all) => all,
        Err(ret) => return ret,
    };
    match ctx.executor.set_mode_tables(all) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => {
            cpp_diag!("install_modes: {}", e);
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
}

/// The carve half of [`nros_cpp_install_modes`]: build the `ModeTables` for
/// the base and every mode of `t` in `t.storage`, over the installed base
/// tables. A mode with its own rows gets a copy of the base specs with its
/// numbers; a mode that aliases (`rows` NULL, `n_rows` 0) gets the base slice
/// itself and takes no storage. Ages alike.
///
/// # Safety
/// `t` must satisfy [`nros_cpp_install_modes`]'s contract, with
/// `t.n_modes > 0`.
#[cfg(feature = "rmw-cffi")]
unsafe fn carve_mode_tables(
    base_rows: &'static [nros::monitor::MonitorSpec],
    base_ages: &'static [nros::monitor::AgeMonitorSpec],
    t: &nros_cpp_mode_tables_t,
) -> Result<&'static [nros::monitor::ModeTables], nros_cpp_ret_t> {
    use core::mem::size_of;
    use nros::monitor::{AgeMonitorSpec, ModeDeadline, ModeTables, MonitorSpec};
    if t.modes.is_null() || t.storage.is_null() || !(t.storage as usize).is_multiple_of(8) {
        return Err(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    let modes = unsafe { core::slice::from_raw_parts(t.modes, t.n_modes) };
    let nd = t.n_base_deadlines;
    if nd > 0 && t.base_deadlines.is_null() {
        return Err(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    // A mode aliases the base table when it states no rows at all.
    let own_rows = |m: &nros_cpp_mode_t| !(m.n_rows == 0 && m.rows.is_null());
    let own_ages = |m: &nros_cpp_mode_t| !(m.n_ages == 0 && m.ages.is_null());
    for m in modes {
        if (own_rows(m) && (m.n_rows != base_rows.len() || m.rows.is_null()))
            || (own_ages(m) && (m.n_ages != base_ages.len() || m.ages.is_null()))
            || m.n_deadlines != nd
            || (nd > 0 && m.deadlines.is_null())
        {
            cpp_diag!(
                "install_modes: a mode has {} rate and {} age rows, the base {} and {}",
                m.n_rows,
                m.n_ages,
                base_rows.len(),
                base_ages.len()
            );
            return Err(NROS_CPP_RET_INVALID_ARGUMENT);
        }
    }
    let n = t.n_modes;
    let rows_bytes = core::mem::size_of_val(base_rows);
    let ages_bytes = core::mem::size_of_val(base_ages);
    let specs_total: usize = modes
        .iter()
        .map(|m| {
            (if own_rows(m) { rows_bytes } else { 0 }) + (if own_ages(m) { ages_bytes } else { 0 })
        })
        .sum();
    let per_deadlines = nd * size_of::<ModeDeadline>();
    let needed = (n + 1) * (size_of::<ModeTables>() + per_deadlines) + specs_total;
    if needed > t.storage_len {
        cpp_diag!(
            "install_modes: storage holds {} bytes, the modes need {}",
            t.storage_len,
            needed
        );
        return Err(NROS_CPP_RET_FULL);
    }
    let base = t.storage as *mut u8;
    let pairs = base as *mut ModeTables;
    let mut at = (n + 1) * size_of::<ModeTables>();
    // phase-462 W4c -- one table's deadline rows, copied after every spec
    // region with `sc` translated through `sc_ids`. `'static`: the storage
    // outlives the executor (see Safety).
    let mut dl_at = (n + 1) * size_of::<ModeTables>() + specs_total;
    let mut copy_deadlines =
        |src: *const nros_cpp_mode_deadline_t| -> Option<&'static [ModeDeadline]> {
            if nd == 0 {
                return Some(&[]);
            }
            let dst = unsafe { base.add(dl_at) } as *mut ModeDeadline;
            let rows = unsafe { core::slice::from_raw_parts(src, nd) };
            for (i, r) in rows.iter().enumerate() {
                let sc = if t.sc_ids.is_null() {
                    r.sc
                } else if usize::from(r.sc) < t.n_sc_ids {
                    unsafe { *t.sc_ids.add(usize::from(r.sc)) }
                } else {
                    return None;
                };
                unsafe {
                    core::ptr::write(
                        dst.add(i),
                        ModeDeadline {
                            sc,
                            deadline_us: r.deadline_us,
                        },
                    )
                };
            }
            dl_at += per_deadlines;
            Some(unsafe { core::slice::from_raw_parts(dst, nd) })
        };
    let Some(base_dl) = copy_deadlines(t.base_deadlines) else {
        cpp_diag!("install_modes: a deadline row names a sched task past `n_sc_ids`");
        return Err(NROS_CPP_RET_INVALID_ARGUMENT);
    };
    unsafe {
        core::ptr::write(
            pairs,
            ModeTables {
                monitors: base_rows,
                ages: base_ages,
                deadlines: base_dl,
                switch_budget_ms: 0,
                reaction: "",
            },
        )
    };
    for (k, m) in modes.iter().enumerate() {
        let monitors: &'static [MonitorSpec] = if own_rows(m) {
            let specs = unsafe { base.add(at) } as *mut MonitorSpec;
            let rows = unsafe { core::slice::from_raw_parts(m.rows, m.n_rows) };
            for (i, (b, r)) in base_rows.iter().zip(rows).enumerate() {
                let spec = MonitorSpec {
                    // The tolerance is the producing timer's jitter, which
                    // no mode changes: it comes from the base row.
                    min_rate_hz_milli: r.min_rate_hz_milli,
                    max_latency_ms: r.max_latency_ms,
                    route_max_latency_ms: r.route_max_latency_ms,
                    route_deadline_ms: r.route_deadline_ms,
                    ..*b
                };
                unsafe { core::ptr::write(specs.add(i), spec) };
            }
            at += rows_bytes;
            // `'static`: the storage outlives the executor (see Safety).
            unsafe { core::slice::from_raw_parts(specs, base_rows.len()) }
        } else {
            base_rows
        };
        let ages: &'static [AgeMonitorSpec] = if own_ages(m) {
            let age_specs = unsafe { base.add(at) } as *mut AgeMonitorSpec;
            let ages = unsafe { core::slice::from_raw_parts(m.ages, m.n_ages) };
            for (i, (b, r)) in base_ages.iter().zip(ages).enumerate() {
                let spec = AgeMonitorSpec {
                    max_latency_ms: r.max_latency_ms,
                    max_outage_ms: r.max_outage_ms,
                    ..*b
                };
                unsafe { core::ptr::write(age_specs.add(i), spec) };
            }
            at += ages_bytes;
            unsafe { core::slice::from_raw_parts(age_specs, base_ages.len()) }
        } else {
            base_ages
        };
        let Some(deadlines) = copy_deadlines(m.deadlines) else {
            cpp_diag!("install_modes: a deadline row names a sched task past `n_sc_ids`");
            return Err(NROS_CPP_RET_INVALID_ARGUMENT);
        };
        let reaction: &'static str = if m.reaction.is_null() {
            ""
        } else {
            // SAFETY: a static NUL-terminated string from the generated entry
            // (see Safety); a non-UTF-8 key reports as "".
            unsafe { core::ffi::CStr::from_ptr(m.reaction) }
                .to_str()
                .unwrap_or("")
        };
        unsafe {
            core::ptr::write(
                pairs.add(k + 1),
                ModeTables {
                    monitors,
                    ages,
                    deadlines,
                    switch_budget_ms: m.switch_budget_ms,
                    reaction,
                },
            )
        };
    }
    Ok(unsafe { core::slice::from_raw_parts(pairs, n + 1) })
}

/// Ask every executor to judge by mode `id`'s tables (0 =
/// the base contract), applied at each executor's next spin. The C spelling
/// of `nros::monitor::request_mode`; the entry names each id as
/// `NROS_MODE_<NAME>`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_request_mode(id: u16) {
    nros::monitor::request_mode(id);
}

/// One drained contract violation, the C spelling of
/// `nros_node::executor::monitor::Violation`. `rule` and `fqn` are NOT
/// NUL-terminated (they are the runtime's own `&'static str`s), hence the
/// explicit lengths; print them with `%.*s`.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_violation_t {
    /// Rule id in the play_launch vocabulary (`rate-hierarchy-runtime`, ...).
    pub rule: *const c_char,
    pub rule_len: usize,
    /// Violating endpoint ref, from the installed row's `fqn`.
    pub fqn: *const c_char,
    pub fqn_len: usize,
    /// Measured value; unit is per rule (milli-Hz for rate, ms for age and
    /// latency, us for deadline misses).
    pub measured: u32,
    /// Declared bound, same unit as `measured`.
    pub declared: u32,
    /// The level a `hazard-level-runtime` report names (not
    /// NUL-terminated, like `rule`); empty, with `level_len` 0, for every
    /// other rule.
    pub level: *const c_char,
    pub level_len: usize,
}

/// Drain callback: called once per pending violation, in ring order.
#[cfg(feature = "rmw-cffi")]
pub type nros_cpp_violation_cb_t =
    Option<unsafe extern "C" fn(ctx: *mut c_void, v: *const nros_cpp_violation_t)>;

/// Drain every pending contract violation from this executor's ring, the C++
/// mirror of `Executor::drain_violations`. The entry glue hands each one to
/// the reporter it links (the same rule vocabulary play_launch enforces on
/// the Linux side). Call between spins, never from a callback.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `cb` must
/// be a valid function pointer; `ctx` is passed through untouched.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_drain_violations(
    handle: *mut c_void,
    cb: nros_cpp_violation_cb_t,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(cb) = cb else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if let Err(ret) = cpp.refuse_in_dispatch() {
        return ret;
    }
    cpp.executor.drain_violations(|v| {
        let out = nros_cpp_violation_t {
            rule: v.rule.as_ptr() as *const c_char,
            rule_len: v.rule.len(),
            fqn: v.fqn.as_ptr() as *const c_char,
            fqn_len: v.fqn.len(),
            measured: v.measured,
            declared: v.declared,
            level: v.level.as_ptr() as *const c_char,
            level_len: v.level.len(),
        };
        unsafe { cb(ctx, &out) };
    });
    NROS_CPP_RET_OK
}

/// Turn the executor's drain-and-report hook on or off
/// (`Executor::set_violation_drain_report`): at the end of every spin the ring
/// is drained and each entry logged with its sequence number and the
/// `total` / `dropped` counters. The generated C/C++ entries call this when the
/// image sets `CONFIG_NROS_VIOLATION_DRAIN_REPORT`. Call from setup, never from
/// a callback.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_violation_drain_report(
    handle: *mut c_void,
    enabled: bool,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    cpp.executor.set_violation_drain_report(enabled);
    NROS_CPP_RET_OK
}

/// The violation counters of one executor.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct nros_cpp_violation_counts_t {
    /// Violations stored since boot; the newest pending entry has this
    /// sequence number.
    pub total: u32,
    /// Entries evicted from the full ring before a drain took them (the ring
    /// keeps the LATEST `NROS_EXECUTOR_MAX_VIOLATIONS`).
    pub dropped: u32,
    /// Verdicts reached before the monitors armed: counted, never stored.
    pub suppressed_before_arm: u32,
    /// Whether this executor's monitors are armed.
    pub armed: bool,
}

/// Read one executor's violation counters.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL; `out` must
/// be NULL or point at writable storage for one `nros_cpp_violation_counts_t`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_violation_counts(
    handle: *mut c_void,
    out: *mut nros_cpp_violation_counts_t,
) -> nros_cpp_ret_t {
    let Some(cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(out) = (unsafe { out.as_mut() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    *out = nros_cpp_violation_counts_t {
        total: cpp.executor.violations_total(),
        dropped: cpp.executor.violations_dropped(),
        suppressed_before_arm: cpp.executor.violations_suppressed_before_arm(),
        armed: cpp.executor.monitors_armed(),
    };
    NROS_CPP_RET_OK
}

/// Choose when this executor's contract monitors arm,
/// overriding the build default (`CONFIG_NROS_MONITOR_ARM_ON_CALL`,
/// `CONFIG_NROS_MONITOR_ARM_GRACE_MS`). `on_call`: wait for
/// `nros_cpp_monitors_arm()`; `grace_ms`: arm anyway that long after the first
/// spin (0 = no deadline). Call before the first spin.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_monitor_arming(
    handle: *mut c_void,
    on_call: bool,
    grace_ms: u32,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    cpp.executor.set_monitor_arming(on_call, grace_ms);
    NROS_CPP_RET_OK
}

/// The application's start-up is over: arm the contract
/// monitors of every executor in the image that waits for it. Safe from any
/// thread and from a callback (it bumps an atomic; each executor arms at its
/// next spin). The C spelling is `rclc_monitors_arm()`; this is the same call
/// on the C++ ABI, wrapped by `nros::arm_monitors()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_monitors_arm() {
    nros::monitor::request_monitor_arming();
}

/// Emit one application trace event `(id, arg)` through the installed trace
/// sink, on the path the executor's own callback events take. `id` must be in
/// 1..=15, the application's block; ids from 16 up are the executor's and
/// answer `NROS_CPP_RET_INVALID_ARGUMENT` with an error log, emitting nothing.
/// No sink installed, or a build without callback tracing: `NROS_CPP_RET_OK`
/// and nothing emitted. The C spelling is `rclc_trace_marker()`; this is the
/// same call on the C++ ABI, wrapped by `rclcpp::trace_marker()`.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_trace_marker(id: u32, arg: u32) -> nros_cpp_ret_t {
    match nros_node::executor::trace_marker::emit_app_marker(id, arg) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => {
            cpp_diag!("rclcpp::trace_marker: {}", e);
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
}

/// Install `reader` as the counter the executor's timing probe reads,
/// counting at `clock_hz` and `bits` wide; `NULL` goes back to the platform
/// clock. Answers `NROS_CPP_RET_OK` when the probe is built in
/// (`pass-timing-probe`) and `NROS_CPP_RET_NOT_ALLOWED` when it is not (the
/// call then does nothing). The C spelling is `rclc_set_timing_cycle_reader()`,
/// whose documentation carries a Cortex-R52 PMCCNTR example; this is the same
/// call on the C++ ABI, wrapped by `rclcpp::set_timing_cycle_reader()`.
///
/// # Safety
/// `reader` must be a valid function pointer with this C ABI, or `NULL`;
/// re-entrant, non-blocking, non-unwinding, and valid until replaced.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_set_timing_cycle_reader(
    reader: Option<unsafe extern "C" fn() -> u64>,
    clock_hz: u64,
    bits: u32,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "pass-timing-probe", feature = "rmw-cffi"))]
    {
        nros_node::executor::pass_probe::set_cycle_reader(reader.map(|f| (f, clock_hz, bits)));
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "pass-timing-probe", feature = "rmw-cffi")))]
    {
        let _ = (reader, clock_hz, bits);
        NROS_CPP_RET_NOT_ALLOWED
    }
}

/// Print the timing probe's table now, through the `nros` logger, without
/// resetting it; safe from any task. Answers `NROS_CPP_RET_OK` when the probe
/// is built in and `NROS_CPP_RET_NOT_ALLOWED` when it is not. The C spelling
/// is `rclc_print_timing_report()`; wrapped by `rclcpp::print_timing_report()`.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_print_timing_report() -> nros_cpp_ret_t {
    #[cfg(all(feature = "pass-timing-probe", feature = "rmw-cffi"))]
    {
        nros_node::executor::pass_probe::log_report();
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "pass-timing-probe", feature = "rmw-cffi")))]
    {
        NROS_CPP_RET_NOT_ALLOWED
    }
}

/// Declare one `from -> to` remap for a node, from the C++ side of the ABI.
///
/// `node_namespace` may be NULL, which means `/`; every other pointer is
/// required and a NULL one answers `NROS_CPP_RET_INVALID_ARGUMENT` rather than
/// faulting. A full remap table answers `NROS_CPP_RET_FULL`.
///
/// This writes the executor's RUNTIME remap table, for
/// hand-written callers. The generated entry no longer calls it: its launch
/// rules are one flash table (`nros_cpp_set_launch_remaps`). On bare metal the
/// runtime table is 0 slots unless `NROS_EXECUTOR_RUNTIME_REMAPS` states some,
/// so the call answers `NROS_CPP_RET_FULL` and logs why.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
/// `node_name`, `from` and `to` must each point at a NUL-terminated C string
/// that stays valid for the duration of the call; `node_namespace` must too
/// unless it is NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_declare_remap(
    handle: *mut c_void,
    node_name: *const c_char,
    node_namespace: *const c_char,
    from: *const c_char,
    to: *const c_char,
) -> nros_cpp_ret_t {
    if node_name.is_null() || from.is_null() || to.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(node_name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let ns_str = if node_namespace.is_null() {
        "/"
    } else {
        match unsafe { cstr_to_str(node_namespace) } {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        }
    };
    let from_str = match unsafe { cstr_to_str(from) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let to_str = match unsafe { cstr_to_str(to) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    match ctx
        .executor
        .declare_remap(name_str, ns_str, from_str, to_str)
    {
        Ok(()) => NROS_CPP_RET_OK,
        // Issue 1971 -- refused by name: a bare-metal image has no runtime
        // table (its launch rules are the flash table), and a full or too-long
        // rule is a refusal, never a dropped rule.
        Err(e) => {
            cpp_diag!("{e}");
            match e {
                nros_node::RemapRefused::TooLong => NROS_CPP_RET_INVALID_ARGUMENT,
                nros_node::RemapRefused::NoRuntimeTable | nros_node::RemapRefused::TableFull => {
                    NROS_CPP_RET_FULL
                }
            }
        }
    }
}

/// One launch `<remap from= to=/>` rule as the generated C/C++ entry emits it:
/// four NUL-terminated strings with static
/// lifetime (literals in the entry's `.rodata`). `node_namespace` NULL or
/// empty is the root namespace.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_launch_remap_t {
    /// The owning node's name.
    pub node_name: *const c_char,
    /// The owning node's namespace (`/`; NULL or empty also means root).
    pub node_namespace: *const c_char,
    /// The name as written in the source.
    pub from: *const c_char,
    /// The replacement.
    pub to: *const c_char,
}

// The C row IS `nros_node::LaunchRemap`: same four pointers, same order, both
// `#[repr(C)]`, so the table is lent to the runtime without a copy.
#[cfg(feature = "rmw-cffi")]
const _: () = {
    assert!(
        core::mem::size_of::<nros_cpp_launch_remap_t>()
            == core::mem::size_of::<nros_node::LaunchRemap>()
    );
    assert!(
        core::mem::align_of::<nros_cpp_launch_remap_t>()
            == core::mem::align_of::<nros_node::LaunchRemap>()
    );
};

/// Install the image's launch remap table: ONE `static const` table the
/// generated entry emits, read by every executor. Launch rules stay AUTHORITATIVE over
/// `--ros-args -r` rules.
///
/// Call it once at boot, BEFORE the board runner sets up any sched task or the
/// entry builds any node: an rclcpp-shape constructor registers its entities
/// immediately. The generated entry does exactly that.
///
/// Returns `NROS_CPP_RET_OK`, or `NROS_CPP_RET_INVALID_ARGUMENT` when `table`
/// is NULL with `len > 0`, or a row has a NULL node name, `from` or `to`, or a
/// string that is not UTF-8 (nothing is installed then).
///
/// # Safety
/// `table` must point at `len` rows that, with every string they point at,
/// live for the rest of the program and are never written (a `static const`
/// array of string literals).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_set_launch_remaps(
    table: *const nros_cpp_launch_remap_t,
    len: usize,
) -> nros_cpp_ret_t {
    let rows: &'static [nros_node::LaunchRemap] = if len == 0 {
        &[]
    } else if table.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    } else {
        // SAFETY: the caller's contract (`len` static, immutable rows), and the
        // two row types share one layout (asserted above).
        unsafe { core::slice::from_raw_parts(table as *const nros_node::LaunchRemap, len) }
    };
    match nros_node::set_launch_remaps(rows) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => {
            cpp_diag!("nros_cpp_set_launch_remaps: {e}");
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
}

/// One baked RMW session property as the generated C/C++ entry emits it:
/// two NUL-terminated strings with static
/// lifetime (literals in the entry's `.rodata`), lowered at build time from
/// the bringup's own `rmw/<backend>` file.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_session_property_t {
    /// The backend's property name (`connect`, `listen`, `mode`, ...).
    pub key: *const c_char,
    /// Its value.
    pub value: *const c_char,
}

// The C row IS `nros_node::SessionProperty`: same two pointers, same order,
// both `#[repr(C)]`, so the table is lent to the runtime without a copy.
#[cfg(feature = "rmw-cffi")]
const _: () = {
    assert!(
        core::mem::size_of::<nros_cpp_session_property_t>()
            == core::mem::size_of::<nros_node::SessionProperty>()
    );
    assert!(
        core::mem::align_of::<nros_cpp_session_property_t>()
            == core::mem::align_of::<nros_node::SessionProperty>()
    );
};

/// Install the image's baked RMW session properties: ONE `static const`
/// table the generated entry emits, handed to the backend by every default
/// session open that states none of its own.
///
/// Call it once at boot, BEFORE the board runner opens any session. The
/// generated entry does exactly that.
///
/// Returns `NROS_CPP_RET_OK`, or `NROS_CPP_RET_INVALID_ARGUMENT` when `table`
/// is NULL with `len > 0`, a row has a NULL or non-UTF-8 string, or there are
/// more rows than one session open carries (nothing is installed then).
///
/// # Safety
/// `table` must point at `len` rows that, with every string they point at,
/// live for the rest of the program and are never written (a `static const`
/// array of string literals).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_set_session_properties(
    table: *const nros_cpp_session_property_t,
    len: usize,
) -> nros_cpp_ret_t {
    let rows: &'static [nros_node::SessionProperty] = if len == 0 {
        &[]
    } else if table.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    } else {
        // SAFETY: the caller's contract (`len` static, immutable rows), and the
        // two row types share one layout (asserted above).
        unsafe { core::slice::from_raw_parts(table as *const nros_node::SessionProperty, len) }
    };
    match nros_node::set_session_properties(rows) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => {
            cpp_diag!("nros_cpp_set_session_properties: {e}");
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
}

/// Issue 2073 -- the image's `[image.<id>] ros_args` / `params_files`, baked
/// by `build.rs` from `NROS_CPP_BAKED_ROS_ARGS`. Empty unless the leaf states
/// them.
#[cfg(feature = "rmw-cffi")]
mod baked_ros_args {
    include!(concat!(env!("OUT_DIR"), "/baked_ros_args.rs"));
}

/// Whether this image baked arguments of its own, so
/// `rclcpp::init` reaches [`nros_cpp_install_argv_remaps`] even when the
/// command line holds no `--ros-args` (a board's is empty).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_baked_ros_args_present() -> bool {
    !baked_ros_args::BAKED_ARGV.is_empty()
}

/// Honour `--ros-args` from a C++ `argc`/`argv`: parse it with rcl's grammar
/// and install the `-r`/`--remap` rules as the executor's FALLBACK remap tier,
/// beneath the launch rules `nros_cpp_declare_remap` records.
///
/// This is the C++ face of `nros_node::ros_args::apply_ros_args`, the same
/// parse and the same refusals as Rust's `nros::Context::new`. With the
/// `param-store` feature it is `apply_ros_args_with_params`:
/// `-p` overrides and `--params-file` files (read with `std::fs`; refused on a
/// target without `std`) are installed as parameter overrides, applied when a
/// node declares the parameter. Without it they are REFUSED by name, as are
/// identity remaps (`__node`, `__ns`), enclaves, log flags and unknown tokens
/// in every build — never skipped.
///
/// * `handle` NULL — VALIDATE only: nothing is installed, so a caller can
///   refuse a bad vector before it opens a session.
/// * `handle` an open executor — install, all or nothing.
///
/// On a refusal the reason is written into `why` (NUL-terminated, truncated
/// to `why_len`) when `why` is non-NULL. Returns `NROS_CPP_RET_OK`,
/// `NROS_CPP_RET_INVALID_ARGUMENT` (refused argument, or a bad handle/argv),
/// or `NROS_CPP_RET_FULL` (the rules do not fit the remap table).
///
/// An argument that is not UTF-8 is read as a placeholder token, so outside a
/// `--ros-args` scope it is ignored like any program argument and inside one
/// it is refused as unknown.
///
/// # Safety
/// `handle` must be NULL or a live executor handle from this ABI. `argv` must
/// point at `argc` NUL-terminated C strings (it may be NULL when `argc` is 0).
/// `why` must be NULL or point at `why_len` writable bytes.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_install_argv_remaps(
    handle: *mut c_void,
    argc: c_int,
    argv: *const *const c_char,
    why: *mut c_char,
    why_len: usize,
) -> nros_cpp_ret_t {
    use nros_node::ros_args::ApplyError;
    #[cfg(not(all(feature = "param-store", feature = "alloc")))]
    use nros_node::ros_args::apply_ros_args;

    // ONE writer for every refusal text, so the two builds below share its
    // single `unsafe` (the census counts sites, not branches).
    let report = |msg: core::fmt::Arguments<'_>| {
        if why.is_null() || why_len == 0 {
            return;
        }
        let out = unsafe { core::slice::from_raw_parts_mut(why.cast::<u8>(), why_len) };
        let mut w = TruncatingWriter { buf: out, len: 0 };
        let _ = core::fmt::write(&mut w, msg);
        let end = w.len.min(why_len - 1);
        out[end] = 0;
    };

    if argc < 0 || (argc > 0 && argv.is_null()) {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let arg = |i: usize| {
        let p = unsafe { *argv.add(i) };
        if p.is_null() {
            "<null argument>"
        } else {
            unsafe { cstr_to_str(p) }.unwrap_or("<non-UTF-8 argument>")
        }
    };
    // Issue 2073 -- the image's baked arguments go right after the program
    // name, so the real command line (a host's) follows them and still wins.
    let args = (0..argc as usize)
        .take(1)
        .map(arg)
        .chain(baked_ros_args::BAKED_ARGV.iter().copied())
        .chain((1..argc as usize).map(arg));
    // NULL handle: VALIDATE only. Resolved once, for both builds.
    let mut ctx_ref = if handle.is_null() {
        None
    } else {
        let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        Some(ctx)
    };
    let executor = ctx_ref.as_mut().map(|ctx| &mut *ctx.executor);

    // phase-482 W5 — an image that can hold parameter overrides honours
    // `-p` and `--params-file` too. Without the parameter store the remap-only
    // parse refuses them by name, as before. Overrides are held on the heap
    // (`nros-node`'s `apply_ros_args_with_params` is `alloc`-only), so a
    // heap-free image with a carved store refuses them by name too (issue 2115).
    #[cfg(all(feature = "param-store", feature = "alloc"))]
    {
        use nros_node::ros_args::{ApplyParamsError, apply_ros_args_with_params};
        let read_file = |path: &str| -> Result<alloc::string::String, alloc::string::String> {
            // Issue 2073 -- a file the image baked is read from the image,
            // on every target: on a board it is the only copy there is.
            if let Some((_, text)) = baked_ros_args::BAKED_PARAMS_FILES
                .iter()
                .find(|(name, _)| *name == path)
            {
                return Ok(alloc::string::String::from(*text));
            }
            // phase-359 W10 stage C — through the C library, so every image
            // inside a host process reads it (it was `std`-only).
            #[cfg(target_os = "linux")]
            {
                nros::env::read_file(path).map_err(alloc::string::String::from)
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = path;
                Err(alloc::string::String::from(
                    "this target has no file system to read a parameter file from",
                ))
            }
        };
        let args: alloc::vec::Vec<&str> = args.collect();
        match apply_ros_args_with_params(executor, args.iter().copied(), read_file) {
            Ok(_) => NROS_CPP_RET_OK,
            Err(e) => {
                report(format_args!("{e}"));
                match e {
                    ApplyParamsError::Remaps(ApplyError::DoesNotFit(_)) => NROS_CPP_RET_FULL,
                    ApplyParamsError::NoStore => NROS_CPP_RET_ERROR,
                    _ => NROS_CPP_RET_INVALID_ARGUMENT,
                }
            }
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "alloc")))]
    {
        match apply_ros_args(executor, args) {
            Ok(_) => NROS_CPP_RET_OK,
            Err(e) => {
                report(format_args!("{e}"));
                match e {
                    ApplyError::Refused(_) => NROS_CPP_RET_INVALID_ARGUMENT,
                    ApplyError::DoesNotFit(_) => NROS_CPP_RET_FULL,
                }
            }
        }
    }
}

/// `core::fmt::Write` into a fixed byte buffer, silently truncating — the
/// caller NUL-terminates. Truncation is on a byte boundary, so a multi-byte
/// character at the cut may be split; the reader is a C `printf`.
#[cfg(feature = "rmw-cffi")]
struct TruncatingWriter<'b> {
    buf: &'b mut [u8],
    len: usize,
}

#[cfg(feature = "rmw-cffi")]
impl core::fmt::Write for TruncatingWriter<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.buf.len().saturating_sub(1).saturating_sub(self.len);
        let n = room.min(s.len());
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

// ============================================================================
// Phase 274.W1 — RFC-0015 Model 1 primitives (session ⊥ executor + gating FFI)
// ============================================================================

/// Get the session handle from an opened executor.
///
/// Returns an opaque pointer to the underlying RMW session. Pass this to
/// [`nros_cpp_executor_open_over_session`] to open additional executors that
/// share the same session (the per-sched-task borrowed-executor model).
///
/// The returned pointer is valid as long as the primary executor's storage
/// (`nros_cpp_init` / `out_storage`) lives. NULL is returned on null input,
/// and for a session that may not be shared (held inline because its own
/// allocation failed).
///
/// # Safety
/// `executor` must be a valid pointer to a `CppContext` written by `nros_cpp_init()`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_session_handle(executor: *mut c_void) -> *mut c_void {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return core::ptr::null_mut();
    };
    // Phase-573 W3 -- NULL for a session that may not be shared (held inline
    // because its own allocation failed); `open_over_session` refuses NULL.
    match ctx.executor.session_handle() {
        Some(h) => h.into_raw(),
        None => core::ptr::null_mut(),
    }
}

/// The ROS domain an opened executor declares on.
///
/// A sched task opening its executor over the boot executor's session with
/// [`nros_cpp_executor_open_over_session`] passes this, so its entities land
/// on the image's domain. 0 on null input.
///
/// # Safety
/// `executor` must be a valid pointer to a `CppContext` written by
/// `nros_cpp_init()` or `nros_cpp_executor_open_over_session()`.
// GitHub #7499.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_domain_id(executor: *mut c_void) -> u32 {
    match unsafe { cpp_ctx_checked(executor) } {
        Some(ctx) => ctx.domain_id,
        None => 0,
    }
}

/// Open a new `Borrowed` executor over a shared session.
///
/// Opens an executor that **does not own or close** the session on drop (the
/// `Borrowed` session store). This is the per-sched task primitive: the primary
/// executor opened the session once via `nros_cpp_init`; each sched task calls this
/// with the primary's session handle to get its own executor over the same session.
///
/// `node_name` sets the borrowed executor's node identity for graph naming; NULL
/// leaves it unnamed. `domain_id` is the ROS domain every entity of the new
/// executor declares on, its own and the context's: pass the primary's
/// ([`nros_cpp_executor_domain_id`]). The session itself carries no domain.
///
/// # Safety
/// - `session_handle` must be a valid non-null pointer from
///   [`nros_cpp_executor_session_handle`] on a live primary executor.
/// - `out_storage` must be valid caller-provided storage of at least
///   `CPP_EXECUTOR_OPAQUE_U64S * 8` bytes, 8-byte aligned, uninitialised.
/// - The primary executor's storage MUST outlive every borrowed executor built from it.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_open_over_session(
    session_handle: *mut c_void,
    node_name: *const c_char,
    domain_id: u32,
    out_storage: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe { open_over_session(session_handle, node_name, domain_id, out_storage, None) }
}

/// [`nros_cpp_executor_open_over_session`] for one SCHED TASK of a
/// per-sched-task-sized image: the borrowed executor is carved from `backing` at the
/// sizing the image derived for the sched task named `sched_task` (see
/// [`nros_cpp_init_sched_task`] for what is refused).
///
/// # Safety
/// As [`nros_cpp_executor_open_over_session`], plus [`nros_cpp_init_sched_task`]'s
/// contract on `sched_task` and `backing`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_open_over_session_sched_task(
    session_handle: *mut c_void,
    node_name: *const c_char,
    domain_id: u32,
    out_storage: *mut c_void,
    sched_task: *const c_char,
    backing: *mut c_void,
    backing_bytes: usize,
) -> nros_cpp_ret_t {
    let external = match unsafe { sched_task_backing(sched_task, backing, backing_bytes) } {
        Ok(b) => b,
        Err(ret) => return ret,
    };
    unsafe {
        open_over_session(
            session_handle,
            node_name,
            domain_id,
            out_storage,
            Some(external),
        )
    }
}

/// The body of both open-over-session entry points.
#[cfg(feature = "rmw-cffi")]
unsafe fn open_over_session(
    session_handle: *mut c_void,
    node_name: *const c_char,
    domain_id: u32,
    out_storage: *mut c_void,
    external: Option<SchedTaskBacking>,
) -> nros_cpp_ret_t {
    if session_handle.is_null() || out_storage.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    // Reconstruct the SessionHandle from the opaque pointer.
    // SAFETY: caller guarantees this came from nros_cpp_executor_session_handle
    // on a still-live primary executor.
    // GitHub #7499 -- the pointer carries no domain; the member executor must
    // declare on `domain_id`, as the context's own entities do.
    let handle =
        unsafe { nros_node::SessionHandle::from_raw(session_handle) }.with_domain_id(domain_id);

    // phase-271 × 274.W1 — construct in place, heap-free: carve the borrowed
    // executor's per-entry backing from the tail of the caller's `CppContext`
    // buffer (same self-referential-pin model as `nros_cpp_init`'s `open_in`),
    // then open the borrowed executor over it and write it (offset 0) +
    // domain_id. The executor Borrows the session — does NOT open a new RMW
    // session and does NOT close it on drop (the Rust sched-task pattern).
    let ctx_ptr = out_storage as *mut CppContext;
    // Issue 1970 -- the sched task's own backing, or the context's inline tail.
    let (backing, sizing) = match external {
        Some(b) => b,
        None => {
            let Some(sizing) = nros_node::INLINE_SIZING else {
                // issue 1970
                cpp_diag!(
                    "nros: this image sizes its executors per sched task and carries \
                     no inline executor backing; use \
                     `nros_cpp_executor_open_over_session_sched_task`"
                );
                return NROS_CPP_RET_NOT_INIT;
            };
            (unsafe { inline_backing(ctx_ptr) }, sizing)
        }
    };
    // SAFETY: the handle's session is alive (caller's contract); `backing` is
    // sized/aligned for `sizing` and lives for the caller's buffer lifetime,
    // meeting `open_with_session_handle_in`'s contract.
    let mut executor = unsafe { CppExecutor::open_with_session_handle_in(handle, backing, sizing) };

    // Set node identity for graph naming (liveliness key expressions etc.).
    if let Some(name_str) = unsafe { cstr_to_str(node_name) } {
        executor.set_node_identity(name_str, "/");
    }

    // Write directly into caller-provided storage — no heap allocation. The
    // executor's slices already point into `(*ctx_ptr).backing` (its final,
    // pinned location), so moving the `Executor` struct itself is sound.
    unsafe {
        // Issues 0458 / 0387 / 0436 / 1635 — this was the THIRD of three
        // hand-written constructor bodies, and twice the one a new field was
        // missed at (`tag`, then `in_dispatch`), each time killing every
        // borrowed-sched-task executor. All three call `write_context` now, which
        // writes every field and stamps the tag last.
        write_context(ctx_ptr, executor, domain_id);
    }
    NROS_CPP_RET_OK
}

/// Start this executor's timing now, as if it had just been opened: its spin
/// baseline and every timer's last clock reading are re-seeded, so a wait
/// between setup and the first spin is not owed to the timers. A boot that
/// resolves its wall clock before the first spin calls this once, after the
/// resolution. Mirrors `Executor::restart_timing`.
///
/// # Safety
/// `executor` must be a valid pointer to a `CppContext`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_restart_timing(executor: *mut c_void) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    ctx.executor.restart_timing();
    NROS_CPP_RET_OK
}

/// Gate this executor to a set of named callback groups.
///
/// After this call, only callbacks whose `.callback_group()` is in `groups` will
/// register on this executor. Pass `n == 0` or `groups == NULL` to clear the
/// filter (wildcard — accept all groups, which is the default).
///
/// In the per-sched-task model: call this on a borrowed executor BEFORE registering
/// callbacks so only the sched task's groups land here. Mirrors
/// `Executor::set_active_groups`.
///
/// # Safety
/// - `executor` must be a valid pointer to a `CppContext`.
/// - `groups` must be NULL or point to `n` valid null-terminated UTF-8 C strings.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_active_groups(
    executor: *mut c_void,
    groups: *const *const c_char,
    n: usize,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };

    if n == 0 || groups.is_null() {
        // Empty / NULL ⇒ wildcard (clear filter, accept all groups).
        return match ctx.executor.set_active_groups(&[]) {
            Ok(()) => NROS_CPP_RET_OK,
            Err(e) => bind_err_to_ret(e),
        };
    }

    // Collect group names from the C string pointer array onto the stack.
    //
    // issue 1172 — this used to read `n.min(MAX_GROUPS_FFI)` and say so:
    // "silently truncates extras". A 17th group was dropped HERE, before the
    // executor ever saw it, and the sched task then filtered on a set missing an
    // entry. Every drop on this path is now refused instead: a sched task that
    // cannot express its filter must not run with a filter that is quietly
    // narrower than the one it was given.
    const MAX_GROUPS_FFI: usize = 16;
    if n > MAX_GROUPS_FFI {
        return NROS_CPP_RET_FULL;
    }
    // issue 1172 — `groups` is 3N strings: (node name, node namespace, group),
    // repeated, and `n` counts TRIPLES. Flat rather than a struct array so
    // `nros_native_sched_task_spec_t` stays byte-identical — no change to its eight
    // mirrors, its designated initialisers or the three C sched task runners, which
    // pass the array through without reading it. Rust holds the same data as a
    // tuple slice, so the grouping is the compiler's job on that side.
    let mut triples = [("", "", ""); MAX_GROUPS_FFI];
    let mut count = 0usize;

    let ptr_slice = unsafe { core::slice::from_raw_parts(groups, n * 3) };
    for chunk in ptr_slice.chunks_exact(3) {
        let (name, ns, group) = (
            unsafe { cstr_to_str(chunk[0]) },
            unsafe { cstr_to_str(chunk[1]) },
            unsafe { cstr_to_str(chunk[2]) },
        );
        // A NULL or empty GROUP is not a group and never was; skipping it is
        // the documented wildcard-free shape, not a drop. A missing node name
        // IS a malformed triple and is refused — silently treating it as the
        // empty node would recreate the ambiguity this change removes.
        let Some(group) = group.filter(|g| !g.is_empty()) else {
            continue;
        };
        let Some(name) = name else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        triples[count] = (name, ns.unwrap_or("/"), group);
        count += 1;
    }

    // issue 1172 — `n > 0` says the caller HAS a filter, and an empty slice is
    // the WILDCARD. Letting an array whose groups were all empty fall through
    // to `set_active_groups(&[])` would turn "your filter was unusable" into
    // "run everything at this sched task's priority", which is the fail-open this
    // change exists to close.
    if count == 0 {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    match ctx.executor.set_active_groups(&triples[..count]) {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => bind_err_to_ret(e),
    }
}

// ============================================================================
// Phase 274.W2 — RFC-0015 Model 1: native multi-sched-task entry (C-ABI seam)
// ============================================================================

/// Per-sched-task specification for [`nros_board_native_run_sched_tasks`].
///
/// Mirrors `nros_platform::SchedTaskSpec` in C-ABI form. `groups` must point to
/// FLAT `(node name, node namespace, group)` triples — 3 × `n_groups`
/// null-terminated UTF-8 strings; NULL / 0 means "accept all groups"
/// (wildcard — degenerate single-sched-task). `n_groups` counts TRIPLES.
///
/// `setup` is called once on the sched task's thread, with the sched task's borrowed
/// executor handle, AFTER `set_active_groups` — so only the sched task's groups'
/// callbacks register. The boot sched task (index 0) uses the owning executor.
///
/// `priority` is a raw POSIX nice-level adjustment (advisory on Linux
/// without elevated privileges). `stack_bytes` is informational on native
/// (`std::thread` manages the stack). `spin_period_us` is no longer read by
/// the sched task runner: each sched task parks in `spin_once` until its next deadline or
/// arrival. The level runner still bounds a level's park by it.
///
/// # Safety
///
/// `name` must be NULL or a valid null-terminated string.
/// `groups` must be NULL or point to `3 * n_groups` valid null-terminated
/// strings.
/// `setup` must be a valid function pointer or NULL (NULL skips setup — only
/// useful for sched tasks that register no nodes of their own).
// phase-359 W10 — `env`, not `std`. The sched task runtime below spawns PLATFORM
// TASKS now, not `std::thread`s; what it still needs from the host is the
// environment it resolves its locator, domain and spin bound from.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[repr(C)]
pub struct NativeSchedTaskSpecC {
    pub name: *const c_char,
    pub groups: *const *const c_char,
    pub n_groups: usize,
    pub priority: i64,
    pub stack_bytes: usize,
    pub spin_period_us: u64,
    pub setup: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    /// CPU pin + 1; 0 = unpinned (advisory on native v1:
    /// recorded for parity, pinning lands with the W3 executor work).
    pub core_plus1: u32,
    /// ThreadX-only (bake-validated); -1 = unset. Never consumed on native.
    pub preempt_threshold: i64,
    /// Appended field — RTOS-agnostic scheduling class
    /// (`"best_effort"`|`"real_time"`|`"time_triggered"`); NULL = unset.
    /// ABI append-only. One of six hand mirrors of main.h's canonical
    /// `nros_native_sched_task_spec_t` (the others: main.hpp `NativeSchedTaskSpec` and the
    /// three board `nros_sched_task_spec_t`), plus the two entry templates that
    /// initialise it. Gated by `check-ffi-struct-mirrors`; never insert.
    pub sched_task_class: *const c_char,
    /// Sporadic replenishment period (µs); 0 = unset.
    pub period_us: u64,
    /// Execution budget (µs); 0 = unset.
    pub budget_us: u64,
    /// Relative deadline (µs); 0 = unset. Kernel-native consumers apply it
    /// where the RTOS offers the feature (Zephyr EDF); never consumed on
    /// native (the cooperative lowering is codegen-emitted per sched task).
    pub deadline_us: u64,
    /// On-miss action (`"ignore"`|`"warn"`|`"skip"`|`"fault"`); NULL = unset.
    pub deadline_policy: *const c_char,
}

/// [`nros_cpp_monitor_row_t::mechanism`]: the route deadline is
/// checked in the executor's spin loop (catches slowness, not a stuck
/// callback).
pub const NROS_CPP_MECHANISM_EXECUTOR: u8 = 0;
/// [`nros_cpp_monitor_row_t::mechanism`]: the port also supervises
/// the route with its own timer, armed from
/// [`nros_cpp_executor_route_next_due_us`] (catches a stuck callback too).
pub const NROS_CPP_MECHANISM_TIMER: u8 = 1;
/// [`nros_cpp_reaction_event_t::mechanism`] of a subscription's requested
/// deadline the executor keeps (rule `qos-deadline-runtime`).
// GitHub #7582.
pub const NROS_CPP_MECHANISM_QOS: u8 = 2;

/// What the reaction hook receives: the C spelling of
/// `nros_node::executor::monitor::ReactionEvent`, field for field (the layout
/// is asserted equal below, which is what lets the hook be handed to the
/// executor unchanged).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct nros_cpp_reaction_event_t {
    /// The row's `reaction_id` (1-based; 0 = none named).
    pub reaction_id: u32,
    /// Index of the row in the installed table (the sched-context slot for a
    /// `fault` deadline action).
    pub row: u32,
    /// The verdict's rule code: 11 `route-deadline-runtime`, 4
    /// `deadline-miss-runtime`.
    pub rule_code: u32,
    /// Time from the take to the check, ms.
    pub measured_ms: u32,
    /// The deadline, ms.
    pub declared_ms: u32,
    /// The row's `mechanism` (`NROS_CPP_MECHANISM_*`).
    pub mechanism: u8,
    /// The executor's monotonic µs when the
    /// verdict fired; for `hazard-detected`, the detection tick, where the
    /// hazard's rung routes start. 0 when the executor has no clock.
    pub fired_at_us: u64,
}

#[cfg(feature = "rmw-cffi")]
const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    use nros_node::executor::monitor::ReactionEvent as R;
    type C = nros_cpp_reaction_event_t;
    assert!(size_of::<C>() == size_of::<R>() && align_of::<C>() == align_of::<R>());
    assert!(offset_of!(C, reaction_id) == offset_of!(R, reaction_id));
    assert!(offset_of!(C, row) == offset_of!(R, row));
    assert!(offset_of!(C, rule_code) == offset_of!(R, rule_code));
    assert!(offset_of!(C, measured_ms) == offset_of!(R, measured_ms));
    assert!(offset_of!(C, declared_ms) == offset_of!(R, declared_ms));
    assert!(offset_of!(C, mechanism) == offset_of!(R, mechanism));
    assert!(offset_of!(C, fired_at_us) == offset_of!(R, fired_at_us));
};

/// The reaction hook: `hook(event, ctx)`, called on the spin
/// thread inside `nros_cpp_spin_once` when a supervised route passes its
/// deadline (`route-deadline-runtime`; `event->rule_code` is 11), and on a
/// sched context's `fault` deadline action (`rule_code` 4, `reaction_id` 0,
/// `row` = the sched-context slot). It must not block and must not call back
/// into this executor.
pub type nros_cpp_reaction_hook_t =
    Option<unsafe extern "C" fn(event: *const nros_cpp_reaction_event_t, ctx: *mut c_void)>;

/// Install (or, with `hook == NULL`, remove) the executor's
/// reaction hook. A supervised route row (`route_deadline_ms > 0`) whose take
/// is still unanswered at `take + route_deadline_ms` is reported once and the
/// hook is called with the row's `reaction_id`, its index and its `mechanism`.
/// Call after `nros_cpp_install_monitors`, before the first spin.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `hook` and
/// `ctx` must outlive the executor.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_reaction_hook(
    handle: *mut c_void,
    hook: nros_cpp_reaction_hook_t,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // SAFETY: the two event structs have one layout (asserted above), so a
    // function taking a pointer to one is ABI-identical to one taking the
    // other.
    let hook = hook.map(|f| unsafe {
        core::mem::transmute::<
            unsafe extern "C" fn(*const nros_cpp_reaction_event_t, *mut c_void),
            nros_node::executor::monitor::ReactionHookFn,
        >(f)
    });
    cpp.executor.set_reaction_hook(hook.map(|f| (f, ctx)));
    NROS_CPP_RET_OK
}

/// The level this executor runs, 0 the most
/// urgent, written to `*out_level`. It equals the generated
/// `NROS_ENTRY_LEVEL_OF_<node>` (`nros_priority_plan.h`) of every node the
/// executor hosts. An executor its runner never placed is level 0, which is
/// every executor of a one-level image. A supervisor's spin hook (one that
/// wraps `nros_cpp_spin_once`) reads the level of the handle it was given.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL;
/// `out_level` must be writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_level(
    handle: *mut c_void,
    out_level: *mut u8,
) -> nros_cpp_ret_t {
    let Some(cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if out_level.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    unsafe { *out_level = cpp.executor.level() };
    NROS_CPP_RET_OK
}

/// Place this executor at `level` (0 the most urgent), so
/// [`nros_cpp_executor_level`] answers it and its spins check in as it. A
/// runner calls it once per level before the level spins, with the index
/// [`nros_cpp_sched_task_level`] gives its sched task. `INVALID_ARGUMENT` at or past
/// `NROS_CPP_MAX_LEVELS`.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_level(
    handle: *mut c_void,
    level: u8,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if cpp.executor.set_level(level) {
        NROS_CPP_RET_OK
    } else {
        NROS_CPP_RET_INVALID_ARGUMENT
    }
}

/// Install the executor's
/// lock: `ctx` is the port's initialised RECURSIVE, priority-inheriting mutex
/// (`nros_platform_mutex_rec_init`), and `lock` / `unlock` take and give it
/// (`nros_platform_mutex_rec_lock` / `_unlock`). From then on every
/// `nros_cpp_*` entry that touches this executor holds it for its duration.
/// A NULL `ctx` removes the lock. Call it before a second thread can reach
/// the executor; the mutex must outlive it. `INVALID_ARGUMENT` for a handle
/// that is not an executor.
///
/// # Safety
/// `handle` is a live executor handle from this ABI, or NULL; `ctx` is NULL
/// or a mutex `lock` / `unlock` operate on, valid for the executor's life.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_lock(
    handle: *mut c_void,
    lock: unsafe extern "C" fn(*mut c_void) -> i8,
    unlock: unsafe extern "C" fn(*mut c_void) -> i8,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // SAFETY: the caller's contract on `ctx`, `lock` and `unlock`.
    let l = unsafe { nros_node::executor::exec_lock::ExecLock::new(ctx, lock, unlock) };
    cpp.executor.set_exec_lock(l);
    NROS_CPP_RET_OK
}

/// Give the lock
/// [`nros_cpp_executor_set_lock`] installed the port's thread identity
/// (`k_current_get`, `pthread_self`), so a pass releases it around each user
/// callback and around its park: the levels' workers then preempt each
/// other's callbacks. Call it after `nros_cpp_executor_set_lock`, while no second thread can
/// reach the executor. `INVALID_ARGUMENT` with no lock installed.
///
/// # Safety
/// `handle` is a live executor handle from this ABI, or NULL; `thread_id`
/// answers the calling thread's identity from any thread, equal on one
/// thread and distinct across live threads.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_thread_id(
    handle: *mut c_void,
    thread_id: unsafe extern "C" fn() -> usize,
) -> nros_cpp_ret_t {
    // SAFETY: the caller's contract on `handle`; the lock (if any) is taken
    // before the reference exists (RFC-0108 "As built in P9b").
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(l) = cpp.executor.exec_lock() else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // SAFETY: the caller's contract on `thread_id`.
    let l = unsafe { l.with_thread_id(thread_id) };
    cpp.executor.set_exec_lock(Some(l));
    NROS_CPP_RET_OK
}

/// The most levels an image can have (the check-in word's
/// width).
pub const NROS_CPP_MAX_LEVELS: u8 = nros_node::executor::MAX_LEVELS as u8;

/// The level of sched task `index` of a runner's `n` sched tasks: its
/// urgency order among their kernel priorities, 0 the most urgent, equal
/// priorities in array order. The rule `nros dev codegen entry` uses for
/// `NROS_ENTRY_LEVEL_OF_<node>`, so the two agree. The priorities are read
/// from the runner's own tier array: `first_priority` points at tier 0's
/// `int64_t` priority and `stride` is the array's element size, so a runner
/// passes `&sched_tasks[0].priority, sizeof(sched_tasks[0])`. `smaller_is_urgent` is the
/// kernel's direction (Zephyr, ThreadX: true). `-1` on NULL, a zero stride,
/// or an index out of range.
///
/// # Safety
/// `first_priority` must point at the `priority` field of the first of `n`
/// array elements `stride` bytes apart, or be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_sched_task_level(
    first_priority: *const i64,
    stride: usize,
    n: usize,
    index: usize,
    smaller_is_urgent: bool,
) -> i32 {
    if first_priority.is_null() || stride == 0 || index >= n {
        return -1;
    }
    // SAFETY: the caller hands `n` elements `stride` bytes apart; each read is
    // unaligned-safe, since a C array's stride may not keep `i64` alignment
    // on every ABI.
    let at = |i: usize| unsafe {
        first_priority
            .cast::<u8>()
            .add(i * stride)
            .cast::<i64>()
            .read_unaligned()
    };
    nros_node::executor::sched_task_level_by(n, index, smaller_is_urgent, at).map_or(-1, i32::from)
}

/// State how many levels the image runs. A
/// runner calls it once, before its levels spin; an image that never does
/// has one. `INVALID_ARGUMENT` for 0 or more than `NROS_CPP_MAX_LEVELS`.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_set_level_count(n: u8) -> nros_cpp_ret_t {
    if nros_node::executor::set_level_count(n) {
        NROS_CPP_RET_OK
    } else {
        NROS_CPP_RET_INVALID_ARGUMENT
    }
}

/// How many levels the image runs.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_level_count() -> u8 {
    nros_node::executor::level_count()
}

/// The low 32 bits of the executor clock, in microseconds, at
/// `level`'s latest spin, written to `*out_us`; NOT_FOUND while it has not
/// spun. Compare two with a wrapping difference.
///
/// # Safety
/// `out_us` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_level_last_spin_us(
    level: u8,
    out_us: *mut u32,
) -> nros_cpp_ret_t {
    if out_us.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    match nros_node::executor::level_last_spin_us(level) {
        Some(us) => {
            unsafe { *out_us = us };
            NROS_CPP_RET_OK
        }
        None => NROS_CPP_RET_NOT_FOUND,
    }
}

/// Whether every level of the image has
/// spun since the last [`nros_cpp_levels_take_alive`] that returned true.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_levels_alive() -> bool {
    nros_node::executor::every_level_alive()
}

/// The watchdog feed: true when every level
/// has spun since the last true, and the check-ins are then cleared; false,
/// and nothing cleared, while any level has not. A level stuck in a callback
/// stops checking in, so the feed stops even while another level spins.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_levels_take_alive() -> bool {
    nros_node::executor::take_every_level_alive()
}

// ============================================================================
// phase-509 P9 (RFC-0108, amended RFC-0107 step 5) -- the scheduler and its
// levels
// ============================================================================

/// phase-509 P9 -- the tag a scheduler backing carries once opened ("SCHD").
#[cfg(feature = "rmw-cffi")]
const SCHEDULER_MAGIC: u32 = 0x5343_4844;

/// phase-509 P9 / P9b item 4 -- one level's seat in a core's scheduler. P9b
/// (RFC-0108 "As built in P9b"): a level is a WORKER over the core's one
/// executor, not an executor of its own -- its record ([`BandWorker`]: its
/// level, its band, its clock), its wake object's waiter ([`BandWaiter`], the
/// arrival path's view of it), the executor it works on (the owner's), the
/// stack its thread was created with, and its name. `#[repr(C)]` with the
/// two records first, so the seat's size is `8 x pointer + 40` at most on
/// every target (`NROS_CPP_SCHEDULER_BACKING_SIZE`).
///
/// [`BandWorker`]: nros_node::executor::BandWorker
/// [`BandWaiter`]: nros_node::executor::BandWaiter
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
struct LevelSeat {
    worker: nros_node::executor::BandWorker,
    /// The worker's waiter, `None` for the adopted level (the executor's own
    /// worker parks on the executor's wake object) and on a platform with no
    /// wake primitive (the level polls).
    waiter: Option<&'static nros_node::executor::BandWaiter>,
    executor: *mut c_void,
    stack_bytes: usize,
    name: *const c_char,
}

#[cfg(feature = "rmw-cffi")]
const _: () = assert!(
    core::mem::size_of::<LevelSeat>() <= 8 * core::mem::size_of::<usize>() + 40,
    "NROS_CPP_SCHEDULER_BACKING_SIZE (rclc/detail/main.h) reserves 8 pointers + 40 per seat"
);

/// phase-509 P9 -- a core's scheduler: the session its levels share, the
/// executor every level works on (P9b: the owner's, the adopted level's) and
/// one seat per level. It lives in the entry's own backing
/// (`NROS_CPP_SCHEDULER_BACKING_SIZE_<core>`), never the heap.
#[cfg(feature = "rmw-cffi")]
#[repr(C)]
struct SchedulerHead {
    magic: u32,
    core: u8,
    n_levels: u8,
    /// The owner's ROS domain, which every level's context records.
    domain_id: u8,
    _pad: u8,
    session: *mut c_void,
    /// phase-509 P9b item 4 -- the core's one executor (the owner's handle).
    owner: *mut c_void,
}

/// The backing bytes a scheduler of `n_levels` levels takes:
/// its head and one seat per level, rounded up to 8. `0` for 0 levels or more
/// than `NROS_CPP_MAX_LEVELS`. The generated
/// `NROS_CPP_SCHEDULER_BACKING_SIZE_<core>` is
/// `NROS_CPP_SCHEDULER_BACKING_SIZE(n)` of `<rclc/detail/main.h>`, which
/// reserves at least this much (8 pointers + 40 per seat, P9b); the entry's
/// backing is refused at open when it is shorter, and the cost report reads
/// the static's size.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_scheduler_backing_size(n_levels: u8) -> usize {
    if n_levels == 0 || n_levels > NROS_CPP_MAX_LEVELS {
        return 0;
    }
    let bytes = core::mem::size_of::<SchedulerHead>()
        + usize::from(n_levels) * core::mem::size_of::<LevelSeat>();
    bytes.next_multiple_of(8)
}

/// The head and seats of an opened scheduler, or `None` for anything that is
/// not one.
///
/// # Safety
/// `scheduler` is NULL or a pointer [`nros_cpp_scheduler_open`] returned.
#[cfg(feature = "rmw-cffi")]
unsafe fn scheduler_parts<'a>(
    scheduler: *mut c_void,
) -> Option<(&'a mut SchedulerHead, &'a mut [LevelSeat])> {
    if scheduler.is_null()
        || !(scheduler as usize).is_multiple_of(core::mem::align_of::<SchedulerHead>())
    {
        return None;
    }
    let head = scheduler.cast::<SchedulerHead>();
    // Read ONLY the tag until it is proven to be ours.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*head).magic)) } != SCHEDULER_MAGIC {
        return None;
    }
    let head = unsafe { &mut *head };
    let n = usize::from(head.n_levels);
    // SAFETY: open checked the backing holds `n` seats after the head.
    let seats = unsafe {
        core::slice::from_raw_parts_mut(
            scheduler
                .cast::<u8>()
                .add(core::mem::size_of::<SchedulerHead>())
                .cast::<LevelSeat>(),
            n,
        )
    };
    Some((head, seats))
}

/// Write an empty scheduler of `n_levels` over `owner`'s `session` into
/// `backing`. `None` when the backing is NULL, misaligned or short, or the
/// count is not a level count.
///
/// # Safety
/// `backing` is NULL or points at `bytes` writable bytes.
#[cfg(feature = "rmw-cffi")]
unsafe fn scheduler_init(
    backing: *mut c_void,
    bytes: usize,
    core: u8,
    n_levels: u8,
    domain_id: u8,
    session: *mut c_void,
    owner: *mut c_void,
) -> Option<*mut c_void> {
    let need = nros_cpp_scheduler_backing_size(n_levels);
    if need == 0
        || backing.is_null()
        || !(backing as usize).is_multiple_of(8)
        || bytes < need
        || session.is_null()
    {
        return None;
    }
    let head = backing.cast::<SchedulerHead>();
    unsafe {
        head.write(SchedulerHead {
            magic: SCHEDULER_MAGIC,
            core,
            n_levels,
            domain_id,
            _pad: 0,
            session,
            owner,
        });
        let seats = backing
            .cast::<u8>()
            .add(core::mem::size_of::<SchedulerHead>())
            .cast::<LevelSeat>();
        for i in 0..usize::from(n_levels) {
            seats.add(i).write(LevelSeat {
                worker: nros_node::executor::BandWorker::new(
                    i as u8,
                    nros_node::executor::Band::ALL,
                ),
                waiter: None,
                executor: core::ptr::null_mut(),
                stack_bytes: 0,
                name: core::ptr::null(),
            });
        }
    }
    Some(backing)
}

/// #6077 -- why `owner`'s executor is not ready for a second level, or
/// `None` when it is (or is not an executor at all, which the caller's own
/// checks refuse). Levels share one executor, so it needs a lock, and the
/// lock needs the thread identity: without it a pass holds the lock across
/// every callback it runs, and a more urgent level waits a whole pass, not
/// one critical section (the blocking bound `exec_lock` documents).
#[cfg(feature = "rmw-cffi")]
unsafe fn levels_lock_refusal(owner: *mut c_void) -> Option<&'static str> {
    // SAFETY: the caller's contract on `owner`; the lock (if any) is taken
    // before the reference exists and dropped before this returns.
    let cpp = unsafe { cpp_ctx_checked(owner) }?;
    match cpp.executor.exec_lock() {
        None => Some(
            "no executor lock is installed: call nros_cpp_executor_set_lock, then \
             nros_cpp_executor_set_thread_id, before a second level opens",
        ),
        Some(l) if !l.has_thread_identity() => Some(
            "the executor lock has no thread identity: call \
             nros_cpp_executor_set_thread_id after nros_cpp_executor_set_lock, or a pass \
             holds the lock across every callback it runs",
        ),
        Some(_) => None,
    }
}

/// Open core
/// `core`'s scheduler in `backing` (`bytes`, 8-aligned, at least
/// [`nros_cpp_scheduler_backing_size`]`(n_levels)`), over the executor
/// `owner` opened (`nros_cpp_init_levels` / `nros_cpp_init`). It states the
/// image's level count (`nros_cpp_set_level_count`); the owner is then seated
/// with [`nros_cpp_level_adopt`] and every other level opened with
/// [`nros_cpp_level_open`]. Returns the scheduler handle (`backing`), or NULL
/// when anything is refused.
///
/// P9b item 4: every level works on `owner`'s executor. Install its lock
/// (`nros_cpp_executor_set_lock`, `_set_thread_id`) before a level opens:
/// with more than one level, a scheduler over an executor with no lock, or a
/// lock without the thread identity, is refused (NULL).
///
/// # Safety
/// `owner` is a live executor handle from this ABI, or NULL; `backing` points
/// at `bytes` writable bytes that outlive every level, or is NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_scheduler_open(
    core: u8,
    n_levels: u8,
    owner: *mut c_void,
    backing: *mut c_void,
    bytes: usize,
) -> *mut c_void {
    if n_levels > 1
        && let Some(why) = unsafe { levels_lock_refusal(owner) }
    {
        cpp_diag!("nros: scheduler for core {core} refused ({n_levels} levels): {why}");
        return core::ptr::null_mut();
    }
    let session = unsafe { nros_cpp_executor_session_handle(owner) };
    let domain_id = unsafe { cpp_ctx_checked(owner) }.map_or(0, |c| c.domain_id as u8);
    let Some(handle) =
        (unsafe { scheduler_init(backing, bytes, core, n_levels, domain_id, session, owner) })
    else {
        cpp_diag!(
            "nros: scheduler for core {core} refused ({n_levels} levels, {bytes} backing bytes; \
             it needs {} and an open owner)",
            nros_cpp_scheduler_backing_size(n_levels)
        );
        return core::ptr::null_mut();
    };
    if nros_cpp_set_level_count(n_levels) != NROS_CPP_RET_OK {
        return core::ptr::null_mut();
    }
    handle
}

/// Seat `executor` at `level`. ALREADY_EXISTS for a seated level,
/// `INVALID_ARGUMENT` for a level past the scheduler's count.
#[cfg(feature = "rmw-cffi")]
fn seat_level(
    seats: &mut [LevelSeat],
    level: u8,
    executor: *mut c_void,
    stack_bytes: usize,
    name: *const c_char,
) -> nros_cpp_ret_t {
    let Some(seat) = seats.get_mut(usize::from(level)) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if !seat.executor.is_null() {
        return NROS_CPP_RET_ALREADY_EXISTS;
    }
    seat.executor = executor;
    seat.stack_bytes = stack_bytes;
    seat.name = name;
    NROS_CPP_RET_OK
}

/// Seat the executor that owns the session (the core's one
/// executor, which runs on the caller's thread) at `level`, and place it
/// there (`nros_cpp_executor_set_level`). `stack_bytes` is the stack its
/// thread runs on; `name` a static string, or NULL.
///
/// P9b item 4: the adopted level is the executor's own worker (it parks on
/// the executor's wake object and drives the transport), and the callbacks
/// its setup registers from now on are its own
/// (`Executor::set_registering_level`).
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL;
/// `executor` a live executor handle or NULL; `name` NULL or a NUL-terminated
/// string that outlives the scheduler.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_level_adopt(
    scheduler: *mut c_void,
    level: u8,
    executor: *mut c_void,
    stack_bytes: usize,
    name: *const c_char,
) -> nros_cpp_ret_t {
    let Some((_, seats)) = (unsafe { scheduler_parts(scheduler) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let ret = seat_level(seats, level, executor, stack_bytes, name);
    if ret != NROS_CPP_RET_OK {
        return ret;
    }
    // SAFETY: the caller's contract on `executor`; the lock is taken before
    // the reference exists.
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if !cpp.executor.set_level(level) {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    cpp.executor.set_registering_level(level);
    NROS_CPP_RET_OK
}

/// Open level `level` of
/// `scheduler` as a WORKER over the core's one executor (the adopted owner's):
/// its record and waiter are seated in the scheduler's backing, its waiter is
/// linked into the executor's arrival routing, and the callbacks registered
/// from now on are the level's (`Executor::set_registering_level`). Call it
/// on the level's own thread, then run the level's setup on the owner's
/// executor handle ([`nros_cpp_scheduler_owner`]), then loop on
/// [`nros_cpp_level_spin_once`]. `stack_bytes` is the stack the level's
/// thread was created with, recorded for
/// [`nros_cpp_scheduler_level_stack_bytes`]. A level costs its seat and its
/// stack; no executor, no backing.
///
/// `NROS_CPP_RET_BAD_SEQUENCE` when the owner's executor has no lock, or a lock without
/// the thread identity (`nros_cpp_executor_set_lock`, `_set_thread_id`): a
/// worker level is a second thread on that executor.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL; `name`
/// NULL or a NUL-terminated string that outlives the scheduler.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_level_open(
    scheduler: *mut c_void,
    level: u8,
    name: *const c_char,
    stack_bytes: usize,
) -> nros_cpp_ret_t {
    let Some((head, seats)) = (unsafe { scheduler_parts(scheduler) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let owner = head.owner;
    // #6077 -- checked before the seat is taken, so a refused open leaves the
    // scheduler as it was.
    if let Some(why) = unsafe { levels_lock_refusal(owner) } {
        cpp_diag!("nros: level {level} refused: {why}");
        return NROS_CPP_RET_BAD_SEQUENCE;
    }
    let ret = seat_level(seats, level, owner, stack_bytes, name);
    if ret != NROS_CPP_RET_OK {
        return ret;
    }
    let seat = &mut seats[usize::from(level)];
    // The level's wake object: the platform's, leaked with the level (one per
    // level for the image's life). None: the level polls. A heap-free image
    // has no wake object at all (the platform's is sized at run time, so it is
    // allocated), and its levels poll, as its executor does (issue 2115).
    #[cfg(feature = "alloc")]
    {
        seat.waiter = nros_node::executor::BandWaiter::platform();
    }
    #[cfg(not(feature = "alloc"))]
    {
        seat.waiter = None;
    }
    seat.worker = match seat.waiter {
        Some(w) => nros_node::executor::BandWorker::new(level, nros_node::executor::Band::ALL)
            .with_waiter(w),
        None => nros_node::executor::BandWorker::new(level, nros_node::executor::Band::ALL),
    };
    // SAFETY: the scheduler's owner is the live executor it was opened over;
    // the lock is taken before the reference exists.
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(owner) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    cpp.executor.attach_band_worker(&seat.worker);
    cpp.executor.set_registering_level(level);
    NROS_CPP_RET_OK
}

/// The core's one executor (the owner's handle):
/// what a level's setup registers its nodes on. NULL for a handle that is not
/// a scheduler.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_scheduler_owner(scheduler: *mut c_void) -> *mut c_void {
    unsafe { scheduler_parts(scheduler) }.map_or(core::ptr::null_mut(), |(h, _)| h.owner)
}

/// Make the callbacks registered from now on level
/// `level`'s, on the core's executor: a runner calls it before each level's
/// setup (the level that opens or adopts is made current already).
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_scheduler_set_registering_level(
    scheduler: *mut c_void,
    level: u8,
) -> nros_cpp_ret_t {
    let Some((head, _)) = (unsafe { scheduler_parts(scheduler) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // SAFETY: as `nros_cpp_level_open`.
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(head.owner) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    cpp.executor.set_registering_level(level);
    NROS_CPP_RET_OK
}

/// Give the registering level its own
/// scheduling context, lowered from its sched task's policy by the common backend
/// (`SchedContext::from_sched_task_policy`): what the level's setup registers from
/// now on binds to it rather than to the executor's default, which every
/// level on the core shares (`Executor::set_level_sched_context`). Call it
/// after [`nros_cpp_level_open`] / [`nros_cpp_level_adopt`] and before the
/// level's setup.
///
/// `kernel_enforces_budget` non-zero says the kernel throttles the level's
/// thread with the same budget and period (NuttX `SCHED_SPORADIC`, Linux
/// `SCHED_DEADLINE`), so the executor does not enforce it a second time. A
/// runner that learns it only later hands it over with
/// [`nros_cpp_sched_context_defer_budget_to_kernel`].
///
/// `class` / `deadline_policy` are NUL-terminated or null (absent);
/// `period_us` / `budget_us` / `deadline_us` use `0` as absent. A level with
/// no policy keeps the default context: `NROS_CPP_RET_OK` with `*out_sc_id`
/// 0. `NROS_CPP_RET_FULL` when no context slot is free.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL; the
/// strings as above; `out_sc_id` a valid `*mut u8`.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_level_set_sched_policy(
    scheduler: *mut c_void,
    class: *const c_char,
    period_us: u64,
    budget_us: u64,
    deadline_us: u64,
    deadline_policy: *const c_char,
    kernel_enforces_budget: u8,
    out_sc_id: *mut u8,
) -> nros_cpp_ret_t {
    use nros_node::executor::sched_context::SchedContext;
    if out_sc_id.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some((head, _)) = (unsafe { scheduler_parts(scheduler) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // SAFETY: as `nros_cpp_level_open`.
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(head.owner) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let text = |p: *const c_char| {
        if p.is_null() {
            None
        } else {
            unsafe { core::ffi::CStr::from_ptr(p) }.to_str().ok()
        }
    };
    let opt_u64 = |v: u64| if v == 0 { None } else { Some(v) };
    unsafe { *out_sc_id = 0 };
    let Some((sc, tt_frame)) = SchedContext::from_sched_task_policy(
        text(class),
        opt_u64(period_us),
        opt_u64(budget_us),
        opt_u64(deadline_us),
        text(deadline_policy),
    ) else {
        return NROS_CPP_RET_OK;
    };
    if let Some(frame_us) = tt_frame {
        cpp.executor.register_time_triggered_dispatcher(frame_us);
    }
    match cpp.executor.set_level_sched_context(sc) {
        Ok(id) => {
            if kernel_enforces_budget != 0 {
                cpp.executor.defer_budget_to_kernel(id);
            }
            unsafe { *out_sc_id = id.0 };
            NROS_CPP_RET_OK
        }
        Err(e) => {
            cpp_diag!(
                "level_set_sched_policy: {} -- the level runs on the default \
                 context, unbudgeted by the executor",
                e
            );
            NROS_CPP_RET_FULL
        }
    }
}

/// The kernel now enforces context `sc_id`'s budget on its
/// level's thread, so the executor stops enforcing it
/// (`Executor::defer_budget_to_kernel`). For a runner that sets the level's
/// policy before its setup and learns the kernel's answer after it.
/// `NROS_CPP_RET_OK` when a cooperative budget was handed over,
/// `NROS_CPP_RET_INVALID_ARGUMENT` when `sc_id` carries none.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_sched_context_defer_budget_to_kernel(
    scheduler: *mut c_void,
    sc_id: u8,
) -> nros_cpp_ret_t {
    let Some((head, _)) = (unsafe { scheduler_parts(scheduler) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // SAFETY: as `nros_cpp_level_open`.
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(head.owner) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if cpp
        .executor
        .defer_budget_to_kernel(nros_node::executor::sched_context::SchedContextId(sc_id))
    {
        NROS_CPP_RET_OK
    } else {
        NROS_CPP_RET_INVALID_ARGUMENT
    }
}

/// One pass of level `level`'s worker over the core's
/// executor: it parks (its wake object, the lock released) for at most
/// `timeout_ms` or until its next timer or an arrival in its band, then runs
/// its band's ready callbacks, most urgent first, releasing the lock around
/// each (`Executor::spin_band_once`). The adopted level spins with
/// `nros_cpp_spin_once` on the owner's handle instead.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL, and
/// `level` was opened with [`nros_cpp_level_open`] on the calling thread
/// (the seat's worker record is that thread's alone).
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_level_spin_once(
    scheduler: *mut c_void,
    level: u8,
    timeout_ms: i32,
) -> nros_cpp_ret_t {
    crate::census_finish_application_if_armed();
    // SAFETY: the caller's contract on `scheduler`.
    let Some((head, seats)) = (unsafe { scheduler_parts(scheduler) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let ctx = head.owner as *mut CppContext;
    let Some(seat) = seats.get_mut(usize::from(level)) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if ctx.is_null() || seat.executor.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // SAFETY (RFC-0108 "As built in P9b", ownership): the owner's tag and
    // executor pointer are read raw, the lock is taken through it, and no
    // reference to the context or the executor lives across the pass.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) } != CPP_CONTEXT_TAG {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // SAFETY: as above; the field is written once at open.
    let exec =
        unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *mut CppExecutor) };
    // SAFETY: `exec` is the owner's live executor.
    let _lock = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
    let timeout = core::time::Duration::from_millis(timeout_ms.max(0) as u64);
    // SAFETY: the lock is held once; the seat's worker record is this
    // level's thread's alone (the caller's contract).
    let _ = unsafe { CppExecutor::spin_band_once(exec, &mut seat.worker, timeout) };
    NROS_CPP_RET_OK
}

/// How many levels `scheduler` holds, 0 for a handle that is
/// not one.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_scheduler_level_count(scheduler: *mut c_void) -> u8 {
    unsafe { scheduler_parts(scheduler) }.map_or(0, |(h, _)| h.n_levels)
}

/// The executor seated at `level`, or NULL.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_scheduler_level_executor(
    scheduler: *mut c_void,
    level: u8,
) -> *mut c_void {
    unsafe { scheduler_parts(scheduler) }
        .and_then(|(_, s)| s.get(usize::from(level)).map(|s| s.executor))
        .unwrap_or(core::ptr::null_mut())
}

/// The stack `level`'s worker thread runs on,
/// as its runner seated it: the derived per-level stack for a spawned level,
/// the caller's thread stack for the adopted one. `0` for an unseated level.
///
/// # Safety
/// `scheduler` is a handle from [`nros_cpp_scheduler_open`] or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_scheduler_level_stack_bytes(
    scheduler: *mut c_void,
    level: u8,
) -> usize {
    unsafe { scheduler_parts(scheduler) }
        .and_then(|(_, s)| s.get(usize::from(level)).map(|s| s.stack_bytes))
        .unwrap_or(0)
}

/// Microseconds from now to the earliest deadline of a pending
/// supervised route (0 when one is due), written to `*out_us`;
/// `UINT64_MAX` when no supervised route is waiting. A port supervising with
/// its own timer (`NROS_CPP_MECHANISM_TIMER`) re-arms it from this after each
/// spin.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL; `out_us`
/// must be writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_route_next_due_us(
    handle: *mut c_void,
    out_us: *mut u64,
) -> nros_cpp_ret_t {
    let Some(cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if out_us.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    unsafe { *out_us = cpp.executor.route_next_due_us().unwrap_or(u64::MAX) };
    NROS_CPP_RET_OK
}

/// An executor's supervised routes, readable from OUTSIDE the
/// spin thread: what [`nros_cpp_executor_route_watch`] fills and
/// [`nros_cpp_route_watch_next_due_us`] reads. The fields are the runtime's;
/// treat the struct as opaque and copy it by value.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_route_watch_t {
    /// The installed monitor table (runtime-private).
    pub table: *const c_void,
    /// Its row count (runtime-private); 0 = nothing to watch.
    pub len: usize,
    /// The executor's microsecond clock (runtime-private).
    pub clock_us: *const c_void,
}

/// Fill `*out` with a watch over this executor's supervised
/// routes. Call on the spin thread (or before the first spin) after
/// `nros_cpp_install_monitors`; the watch stays valid as long as the
/// executor's monitor storage, and reading it never touches the executor. With
/// no monitor table or no clock the watch is empty and reads `UINT64_MAX`.
///
/// Why: a port supervising with its own timer (`NROS_CPP_MECHANISM_TIMER`)
/// that learns a route is answered only from
/// [`nros_cpp_executor_route_next_due_us`] after the spin returns sees a route
/// answered before its due, inside a spin that runs past the due, as a miss at
/// the timer's expiry. The watch reads the answer when it happens.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL; `out` must
/// be writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_route_watch(
    handle: *mut c_void,
    out: *mut nros_cpp_route_watch_t,
) -> nros_cpp_ret_t {
    let Some(cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if out.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let w = match cpp.executor.route_watch() {
        Some(w) => nros_cpp_route_watch_t {
            table: w.table().as_ptr() as *const c_void,
            len: w.table().len(),
            clock_us: w.clock_us() as *const c_void,
        },
        None => nros_cpp_route_watch_t {
            table: core::ptr::null(),
            len: 0,
            clock_us: core::ptr::null(),
        },
    };
    unsafe { *out = w };
    NROS_CPP_RET_OK
}

/// Microseconds from now to the earliest deadline of a pending
/// supervised route, read from the routes' own cells at the moment of the
/// call: 0 when a take is still unanswered at or after its deadline (the
/// executor's verdict: an answer exactly at the deadline is a miss),
/// `UINT64_MAX` when none is waiting. A route the running dispatch has just
/// answered reads as answered. Callable from any thread or an interrupt, while
/// the spin thread is anywhere: no lock, no allocation, no executor.
///
/// # Safety
/// `watch` must be NULL or point at a watch filled by
/// [`nros_cpp_executor_route_watch`] whose executor's monitor storage is still
/// live; `out_us` must be writable.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_route_watch_next_due_us(
    watch: *const nros_cpp_route_watch_t,
    out_us: *mut u64,
) -> nros_cpp_ret_t {
    let Some(w) = (unsafe { watch.as_ref() }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if out_us.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    if w.len == 0 || w.table.is_null() || w.clock_us.is_null() {
        unsafe { *out_us = u64::MAX };
        return NROS_CPP_RET_OK;
    }
    use nros_node::executor::monitor::{MonitorSpec, RouteWatch};
    // SAFETY: the fields were written by `nros_cpp_executor_route_watch` from
    // a `RouteWatch`: a `&'static [MonitorSpec]` and a `fn() -> u64`.
    let table: &'static [MonitorSpec] =
        unsafe { core::slice::from_raw_parts(w.table as *const MonitorSpec, w.len) };
    let clock = unsafe { core::mem::transmute::<*const c_void, fn() -> u64>(w.clock_us) };
    let due = RouteWatch::new(table, clock).next_due_us();
    unsafe { *out_us = due.unwrap_or(u64::MAX) };
    NROS_CPP_RET_OK
}

/// Register a platform deadline source on this executor.
///
/// The seam existed only as a Rust method, so the board entries that go through
/// this ABI — FreeRTOS, NuttX and the C arm of Zephyr, which is the arm the
/// Zephyr FVP lane takes — could not reach it at all. They hold an opaque
/// handle, not a typed `Executor`.
///
/// `next` returns microseconds FROM NOW until this source next needs the
/// executor; `u64::MAX` means nothing pending, which is how an asynchronous
/// source spells itself while breaking the park by signalling instead.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `next` and
/// `ctx` must outlive the executor.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_register_wake_source(
    handle: *mut c_void,
    next: Option<unsafe extern "C" fn(*mut c_void) -> u64>,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(next) = next else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    match cpp.executor.register_wake_source(next, ctx) {
        Ok(_) => NROS_CPP_RET_OK,
        // The table is fixed-capacity and refuses rather than dropping: a
        // source silently discarded would leave the executor sleeping past a
        // deadline it had been told about.
        Err(_) => NROS_CPP_RET_ERROR,
    }
}

/// The wake object a port's park primitive must wait on.
///
/// Returns NULL when this build has no wake primitive linked.
///
/// A `ParkUntilFn` that waits on its own fresh object cannot be broken by the
/// backend's listener, because the listener signals THIS one — and installing
/// such a park makes latency WORSE, since `spin_once` drops the transport
/// drain to non-blocking once a port has parked. Pass this as the park's
/// `ctx`.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_wake_handle(handle: *mut c_void) -> *mut c_void {
    // The EXPORT is `rmw-cffi`; the BODY needs `alloc` too, and the two were
    // not the same predicate. `Executor::wake_raw_ptr` is
    // `cfg(all(alloc, rmw-cffi))` because the `node_wake` it reads is an
    // `Arc<NodeWake>`, so on an `rmw-cffi` build WITHOUT `alloc` this function
    // compiled and the method it calls did not:
    //
    //   error[E0599]: no method named `wake_raw_ptr` found for struct `Executor<'s>`
    //   error: could not compile `nros-cpp` (lib) due to 1 previous error
    //
    // Narrowing the export to match is the wrong direction and measurably
    // worse: `nros_cpp_ffi.h` declares this symbol unconditionally and
    // `nros-board-zephyr`'s `zephyr_run_sched_tasks.c` declares AND calls it
    // unguarded, so a no-alloc Zephyr board would stop LINKING instead of
    // stop compiling — a symbol name where there used to be a cause.
    //
    // NULL is already the answer for "this executor has no wake object":
    // `wake_raw_ptr` returns it when `node_wake` is `None`, and the caller is
    // written for it ("Silent no-op when no wake object exists; that build
    // keeps the millisecond `wake_wait_ms` path it already had"). A build with
    // no `alloc` is a third way to reach that same state, so it gets the same
    // answer rather than a new one. (issue 1449)
    #[cfg(feature = "alloc")]
    {
        match unsafe { cpp_ctx_checked(handle) } {
            Some(cpp) => cpp.executor.wake_raw_ptr(),
            None => core::ptr::null_mut(),
        }
    }
    #[cfg(not(feature = "alloc"))]
    {
        let _ = handle;
        core::ptr::null_mut()
    }
}

/// Install THE primitive this executor blocks on.
///
/// Singular by nature: only one thing can actually wait. `granularity_us` is
/// the finest park the primitive can express, and the port states it because
/// only the port knows — an RTOS tick is a coarser limit than the ABI
/// signature, a timespec primitive a finer one.
///
/// `park` returns 0 when woken by an event, 1 when the deadline expired, and a
/// negative value when it cannot park.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `park` and
/// `ctx` must outlive the executor.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_park_primitive(
    handle: *mut c_void,
    park: Option<unsafe extern "C" fn(*mut c_void, u64) -> i8>,
    ctx: *mut c_void,
    granularity_us: u64,
) -> nros_cpp_ret_t {
    let Some(park) = park else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    cpp.executor.set_park_primitive(park, ctx, granularity_us);
    NROS_CPP_RET_OK
}

/// The wake half of a framework's park slot.
///
/// `hook(ctx)` is called after every signal of this executor's wake object (a
/// backend's arrival, an attributed entity wake), from the signalling context.
/// A PX4 sched task binds it to its work item's `ScheduleNow`, so an arrival from
/// ANY backend schedules the sched task instead of waiting for its next deadline.
/// NULL `hook` clears it.
///
/// Returns `NROS_CPP_RET_UNSUPPORTED` when this build has no wake object.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. `hook` must
/// be thread-safe, non-blocking and O(1), and `ctx` must outlive it: clear the
/// hook before `ctx` goes away.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_wake_hook(
    handle: *mut c_void,
    hook: Option<unsafe extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut cpp) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if cpp.executor.set_wake_hook(hook, ctx) {
        NROS_CPP_RET_OK
    } else {
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare how often this executor's loop intends to come round, in
/// microseconds. `0` (the default) falls back to the `spin_once` timeout.
///
/// The pacing and the blocking bound are separate numbers. A loop that sleeps
/// between spins but passes a fixed timeout to `spin_once` is paced by the
/// sleep, so without this the release-jitter rule judges it against the
/// timeout whatever the contract declared.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_spin_nominal_us(
    handle: *mut c_void,
    us: u64,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    ctx.executor.set_spin_nominal_us(us);
    NROS_CPP_RET_OK
}

/// Declare the loop's cadence, in microseconds, for a loop
/// paced by the `spin_once` wait itself. `0` withdraws it.
///
/// [`nros_cpp_executor_set_spin_nominal_us`] also says the caller paces the
/// loop with its own sleep, so the jitter is reported at 1 us. A loop like
/// `for (;;) nros_cpp_spin_once(h, period_ms)` is paced by a tick-granular
/// park instead: declaring through that call over-claims resolution, and not
/// declaring makes the timeout the period, which is wrong whenever the two
/// differ (a cadence that is not whole milliseconds, or one raised to a
/// floor). This one sets the period of the release grid the loop runs on,
/// keeps the timeout as a bound on each wait, and reports the jitter at the
/// park granularity.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_set_spin_nominal_wait_paced_us(
    handle: *mut c_void,
    us: u64,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    ctx.executor.set_spin_nominal_wait_paced_us(us);
    NROS_CPP_RET_OK
}

/// Of the late wakes [`nros_cpp_executor_release_jitter`]
/// counts, how many were late by more than its `granularity_us`.
///
/// A wake counts as late at one microsecond past its release, so on a loop
/// paced by a tick-granular park nearly every wake is late by a fraction of a
/// tick, by design. This count leaves that rounding out. It is cleared by
/// [`nros_cpp_executor_clear_release_jitter_stats`] with the rest.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
/// `late_beyond` must be NULL or point at writable `uint32_t` storage.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_late_wakes_beyond_granularity(
    handle: *mut c_void,
    late_beyond: *mut u32,
) -> nros_cpp_ret_t {
    let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if !late_beyond.is_null() {
        unsafe { *late_beyond = ctx.executor.late_wakes_beyond_granularity() };
    }
    NROS_CPP_RET_OK
}

/// Which deadline source bounded a park, as
/// [`nros_cpp_executor_last_park`] reports it. `PLATFORM` also carries the
/// index the platform source was registered at.
pub const NROS_CPP_WAKE_SOURCE_CALLER_BUDGET: u8 = 0;
/// A registered timer's next expiry bounded the park.
pub const NROS_CPP_WAKE_SOURCE_TIMER: u8 = 1;
/// The backend's next internal event (lease, heartbeat) bounded the park.
pub const NROS_CPP_WAKE_SOURCE_SESSION: u8 = 2;
/// A platform-registered deadline source bounded the park.
pub const NROS_CPP_WAKE_SOURCE_PLATFORM: u8 = 3;
/// A supervised route's deadline bounded the park.
pub const NROS_CPP_WAKE_SOURCE_ROUTE_DEADLINE: u8 = 4;
/// An open contract-monitor window's close (silence or rate) bounded the park.
pub const NROS_CPP_WAKE_SOURCE_MONITOR_WINDOW: u8 = 5;
/// A service request's timeout, while it waited for its reply, bounded the park.
pub const NROS_CPP_WAKE_SOURCE_CALL_DEADLINE: u8 = 6;
/// A subscription's requested deadline bounded the park.
// GitHub #7573.
pub const NROS_CPP_WAKE_SOURCE_SUBSCRIPTION_DEADLINE: u8 = 7;

/// The C encoding of a `WakeSourceId`: `(code, platform_index)`.
///
/// An exhaustive `match`, deliberately: a new wake source fails to compile here
/// until it is given a code, rather than reaching C as a stale one.
#[cfg(feature = "rmw-cffi")]
fn wake_source_code(src: nros_node::executor::WakeSourceId) -> (u8, u8) {
    use nros_node::executor::WakeSourceId as W;
    match src {
        W::CallerBudget => (NROS_CPP_WAKE_SOURCE_CALLER_BUDGET, 0),
        W::Timer => (NROS_CPP_WAKE_SOURCE_TIMER, 0),
        W::Session => (NROS_CPP_WAKE_SOURCE_SESSION, 0),
        W::Platform(i) => (NROS_CPP_WAKE_SOURCE_PLATFORM, i),
        W::RouteDeadline => (NROS_CPP_WAKE_SOURCE_ROUTE_DEADLINE, 0),
        W::MonitorWindow => (NROS_CPP_WAKE_SOURCE_MONITOR_WINDOW, 0),
        W::CallDeadline => (NROS_CPP_WAKE_SOURCE_CALL_DEADLINE, 0),
        W::SubscriptionDeadline => (NROS_CPP_WAKE_SOURCE_SUBSCRIPTION_DEADLINE, 0),
    }
}

/// Read the release-jitter probe from a C or C++ entry.
///
/// `max_us` is the worst wake past its nominal release since the executor
/// opened; `late_wakes` / `total_wakes` separate one bad wake from a loop that
/// is late every cycle. `granularity_us` is what the measurement is worth: a
/// loop paced by the blocking wait cannot be judged finer than one park
/// granule, and the executor says which case this is.
///
/// Before this the only signal a C entry had was the `release-jitter-runtime`
/// violation line, which fires only at a whole period late — so the maximum,
/// the figure a trace is compared against, could not be read at all.
///
/// Every output pointer may be NULL, meaning "not wanted". Nothing is written
/// when the handle is refused.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. Each
/// non-NULL output must point at writable storage of its type.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_release_jitter(
    handle: *mut c_void,
    max_us: *mut u64,
    late_wakes: *mut u32,
    total_wakes: *mut u32,
    granularity_us: *mut u64,
) -> nros_cpp_ret_t {
    let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let (max, late, total) = ctx.executor.release_jitter();
    let granularity = ctx.executor.release_jitter_granularity_us();
    unsafe {
        if !max_us.is_null() {
            *max_us = max;
        }
        if !late_wakes.is_null() {
            *late_wakes = late;
        }
        if !total_wakes.is_null() {
            *total_wakes = total;
        }
        if !granularity_us.is_null() {
            *granularity_us = granularity;
        }
    }
    NROS_CPP_RET_OK
}

/// How the last park was bounded, from a C or C++ entry.
///
/// `bound_us` is the park the sources agreed on; `achieved_us` is what the
/// platform was actually asked for after rounding up to what its primitive can
/// express. They differ exactly when the request did not land on the
/// platform's grid, and both are reported so the rounding is visible rather
/// than silent. `source` is one of `NROS_CPP_WAKE_SOURCE_*`; `platform_index`
/// is meaningful only for `NROS_CPP_WAKE_SOURCE_PLATFORM` and 0 otherwise.
///
/// Every output pointer may be NULL. Nothing is written when the handle is
/// refused.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL. Each
/// non-NULL output must point at writable storage of its type.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_last_park(
    handle: *mut c_void,
    bound_us: *mut u64,
    achieved_us: *mut u64,
    source: *mut u8,
    platform_index: *mut u8,
) -> nros_cpp_ret_t {
    let Some(ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let (bound, src) = ctx.executor.last_park();
    let achieved = ctx.executor.last_park_achieved_us();
    let (code, index) = wake_source_code(src);
    unsafe {
        if !bound_us.is_null() {
            *bound_us = bound;
        }
        if !achieved_us.is_null() {
            *achieved_us = achieved;
        }
        if !source.is_null() {
            *source = code;
        }
        if !platform_index.is_null() {
            *platform_index = index;
        }
    }
    NROS_CPP_RET_OK
}

/// Reset the release-jitter statistics from a C or C++ entry.
///
/// The executor's maximum, late count and total are since the executor opened,
/// so a single startup outlier pins the maximum for the life of the process.
/// Measured on ASI's FVP image: a ~34 ms wake during boot, and nothing in the
/// steady state could ever show above it. A readout that reports per window
/// calls this after each report, so every report covers its own window.
///
/// # Safety
/// `handle` must be a live executor handle from this ABI, or NULL.
#[cfg(feature = "rmw-cffi")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_executor_clear_release_jitter_stats(
    handle: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(handle) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    ctx.executor.clear_release_jitter_stats();
    NROS_CPP_RET_OK
}

/// Run a native multi-sched-task entry over one
/// shared RMW session.
///
/// Opens ONE session on the calling (boot) thread; spawns `n_sched_tasks - 1`
/// threads each opening a **borrowed** executor (no second RMW session, no
/// double-close). Each thread:
///   1. `nros_cpp_executor_open_over_session` — open borrowed executor.
///   2. `nros_cpp_executor_set_active_groups` — gate to the sched task's groups.
///   3. `setup(executor)` — create + configure nodes (only the sched task's
///      groups' callbacks register).
///   4. `spin_once` loop, parked until the next deadline or arrival, until the
///      shutdown flag (shutdown cancels each sched task's park).
///
/// The boot thread runs the first (highest-priority) sched task on the owning
/// executor; it respects the `$NROS_ENTRY_SPIN_MS` bound for test/CI use.
/// When the boot thread exits its spin loop it signals the other sched tasks (via
/// `Arc<AtomicBool>`) and joins them before closing the session.
///
/// # Safety
/// `sched_tasks` must be a valid pointer to `n_sched_tasks` [`NativeSchedTaskSpecC`] entries,
/// valid for the duration of the call. `session_name` is NULL or a valid
/// null-terminated string.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_sched_tasks(
    session_name: *const c_char,
    sched_tasks: *const NativeSchedTaskSpecC,
    n_sched_tasks: usize,
) -> i32 {
    // Issue 1442 — delegates with a NULL namespace, which is "this image
    // declares none" and resolves to the root. Kept as its own symbol because
    // it is the one a pre-1442 generated entry calls, and an entry TU outlives
    // the library it was generated against (issue 1050's rule).
    unsafe {
        nros_board_native_run_sched_tasks_ns(
            session_name,
            core::ptr::null(),
            sched_tasks,
            n_sched_tasks,
        )
    }
}

/// [`nros_board_native_run_sched_tasks`] with the primary session's
/// NAMESPACE.
///
/// An earlier change threaded the launch-declared namespace to the single-executor
/// runners and carved the sched-task ones out; this closes that carve-out on the
/// hosted C-ABI road. `node_namespace` is what the generated entry reads out of
/// `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or empty means
/// the image declares none, which resolves to the root — NOT to the empty
/// namespace. It is the BAKED rung of the boot-config precedence ladder, and this is
/// the HOSTED runner, so `$NROS_NODE_NAMESPACE` still outranks it
/// (`nros_cpp_init` → `try_resolve_hosted` reads
/// `env.namespace.or(baked.namespace)`).
///
/// What it names is the SESSION. A sched task's own nodes carry their own
/// `(name, namespace, group)` triples in [`NativeSchedTaskSpecC::groups`] (issue
/// 1172) and are untouched by this.
///
/// Additive rather than a fourth parameter on the symbol above, for the reason
/// `nros_cpp_init_rmw` is additive over `nros_cpp_init`: the older
/// spelling is what every already-generated entry TU calls.
///
/// # Safety
/// As [`nros_board_native_run_sched_tasks`], plus: `node_namespace` must be NULL or a
/// valid null-terminated string.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_sched_tasks_ns(
    session_name: *const c_char,
    node_namespace: *const c_char,
    sched_tasks: *const NativeSchedTaskSpecC,
    n_sched_tasks: usize,
) -> i32 {
    // Issue 1597 — kept for an entry TU generated before
    // `nros_board_native_run_sched_tasks_in` existed (issue 1050's rule), exactly as
    // every RTOS `_ns` runner is kept (issue 1568): it takes every sched task's
    // storage in ONE block, at the linked library's own size, and hands it to
    // the runner, so the two spellings run the same code over the same layout.
    // The block outlives every sched task: `_in` joins its sched tasks before it
    // returns.
    if sched_tasks.is_null() || n_sched_tasks == 0 {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let stride = nros_cpp_executor_storage_size();
    let mut storage: alloc::vec::Vec<u64> =
        alloc::vec![0u64; n_sched_tasks * (stride / core::mem::size_of::<u64>())];
    unsafe {
        nros_board_native_run_sched_tasks_in(
            core::ptr::null(),
            0, // nothing stated: the resolver's env and default rungs speak
            session_name,
            node_namespace,
            sched_tasks,
            n_sched_tasks,
            storage.as_mut_ptr().cast(),
            stride,
        )
    }
}

/// [`nros_board_native_run_sched_tasks_ns`] over CALLER-SUPPLIED
/// executor storage, and the runner a generated native sched-task entry calls
/// (`CAbiRunners::takes_executor_storage`).
///
/// The RTOS shape, so every executor in the tree is
/// allocated one way. `executor_storage` holds `n_sched_tasks` blocks of
/// `storage_stride` bytes; block `i` is sched task `i`'s executor (block 0 the boot
/// sched task's, on the calling thread). The generated entry passes a file-scope
/// static sized from the per-build `NROS_CPP_EXECUTOR_STORAGE_SIZE` and its
/// own sched task count, so the bytes are `.bss` the linker places and `mem-report`
/// names. Before this the boot sched task's `CppContext` lived on the caller's stack
/// and each spawned sched task's on its own task stack — `size_of`-exact, but in a
/// place nothing priced, and the one family whose storage took a different
/// road from the shared one.
///
/// A block the linked library calls too small, misaligned or null is REFUSED
/// (`nros_cpp_executor_storage_check`) before any session opens. Ownership
/// stays with the caller: the sched tasks are joined before this returns, so
/// the storage need only outlive the call.
///
/// # Safety
/// As [`nros_board_native_run_sched_tasks_ns`], plus: `executor_storage` must be
/// valid for writes of `n_sched_tasks * storage_stride` bytes for the duration of
/// the call and used by nothing else meanwhile.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_sched_tasks_in(
    locator: *const c_char,
    domain_id: u8,
    session_name: *const c_char,
    node_namespace: *const c_char,
    sched_tasks: *const NativeSchedTaskSpecC,
    n_sched_tasks: usize,
    executor_storage: *mut c_void,
    storage_stride: usize,
) -> i32 {
    // phase-359 W10 — `alloc`/`core`, not `std`: every one of these has a home
    // outside the standard library, and naming them through `std` made this
    // function look like it needed the flavour when what it needs is the
    // process ENVIRONMENT (see the `env` gate above).
    use alloc::{string::String, sync::Arc, vec::Vec};
    use core::sync::atomic::{AtomicBool, Ordering};

    if sched_tasks.is_null() || n_sched_tasks == 0 {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // The one refusal every runner shares (issue 1568), before a byte is
    // written: a block sized from another build's header is named, not overrun.
    let chk = nros_cpp_executor_storage_check(executor_storage, storage_stride);
    if chk != NROS_CPP_RET_OK {
        return chk;
    }
    let storage = executor_storage as *mut u8;

    let sched_task_slice = unsafe { core::slice::from_raw_parts(sched_tasks, n_sched_tasks) };

    // Resolve session name: null / empty → "node".
    let name_resolved: &core::ffi::CStr = if session_name.is_null() {
        c"node"
    } else {
        let s = unsafe { core::ffi::CStr::from_ptr(session_name) };
        if s.is_empty() { c"node" } else { s }
    };

    // issue 0687 — the env overlay that stood here is gone; see the twin in
    // `nros_board_native_run_components_named`. `nros_cpp_init` resolves the
    // locator and domain through the one hosted resolver, so NULL/0 (the unset
    // sentinels) is how this entry says "whatever the environment asked for".
    //
    // Issue 1442 — the NAMESPACE is not one of those: it is the launch-declared
    // identity, so it travels as the BAKED rung rather than being left to the
    // environment. That is the same split `boot_hosted` and
    // `nros_board_native_run_components_named_ns` draw (issue 1434) — connect
    // facts stay env-driven, identity is threaded — and it costs
    // `$NROS_NODE_NAMESPACE` nothing, because the resolver reads
    // `env.namespace.or(baked.namespace)`.
    let ns_resolved: *const c_char = unsafe { optional_cstr_arg(node_namespace) };

    // phase-463 W2 -- the census switch, on this runner for the same reason it
    // is on the single-executor one: a sched-task entry is the shape the derived
    // workspaces take, and a census that could not read one would cover the
    // simpler half of the road only.
    let census = census_out_path();
    if census.is_some() {
        census_select_backend();
    }

    // Issue 1732 — see `nros_board_native_run_components_named_in`.
    install_termination_guard();

    // Block 0 of the caller's storage is the boot sched task's executor.
    let sptr = storage as *mut c_void;
    // The transport's band, before the open creates its tasks.
    #[cfg(target_os = "linux")]
    native_place_transport(sched_task_slice);
    // Issue 2714 -- the environment wins over the stated values, and says so;
    // RFC-0140 D9 -- the stated backend too.
    unsafe { warn_env_overrides_stated_identity(locator, domain_id, core::ptr::null()) };
    let rc = unsafe {
        nros_cpp_init(
            stated_locator(locator),
            domain_id,
            name_resolved.as_ptr(),
            ns_resolved,
            sptr,
        )
    };
    if rc != NROS_CPP_RET_OK {
        return rc as i32;
    }

    // The RESOLVED domain, for the sched tasks that open over the shared session.
    // Reading it back beats re-reading `$ROS_DOMAIN_ID`: this is the value the
    // resolver actually chose, so a baked overlay or a validation failure can
    // never leave the sched tasks on a different domain from the boot executor —
    // which is issue 0656's defect one entry over.
    // SAFETY: `nros_cpp_init` returned OK, so `sptr` is an initialised
    // `CppContext`.
    let domain_id = unsafe { (*(sptr as *const CppContext)).domain_id };

    // Get the shared session handle for borrowed-executor sched task threads.
    let session_handle: usize = unsafe { nros_cpp_executor_session_handle(sptr) } as usize;

    // phase-463 W2 -- a census of a SCHED-TASK entry runs every sched task's setup on the
    // boot executor, in sched task order, and spawns no sched task. Each sched task's setup
    // constructs whole nodes (that is what makes it a sched task and not a callback
    // filter), so the union of them is the entry's entities; the active-groups
    // filter is deliberately not applied, because it selects what DISPATCHES
    // and a census counts what was CREATED.
    if let Some(path) = census {
        // Issue 1419 -- a failing sched task still gets its census written, with the
        // failure as the exit code; see the single-executor runner above.
        let mut setup_rc = 0;
        for sched_task in sched_task_slice {
            let Some(setup_fn) = sched_task.setup else {
                continue;
            };
            setup_rc = unsafe { setup_fn(sptr) };
            if setup_rc != 0 {
                break;
            }
        }
        let rc = census_write(name_resolved, path);
        unsafe { nros_cpp_fini(sptr) };
        return if setup_rc != 0 { setup_rc } else { rc };
    }

    // Boot sched task — apply active_groups + run setup on the owning executor.
    let boot_sched_task = &sched_task_slice[0];
    if !boot_sched_task.groups.is_null() && boot_sched_task.n_groups > 0 {
        unsafe {
            nros_cpp_executor_set_active_groups(
                sptr,
                boot_sched_task.groups,
                boot_sched_task.n_groups,
            );
        }
    }
    if let Some(setup_fn) = boot_sched_task.setup {
        let setup_rc = unsafe { setup_fn(sptr) };
        if setup_rc != 0 {
            unsafe { nros_cpp_fini(sptr) };
            return setup_rc;
        }
    }

    crate::cpp_info!(
        "nros: multi-sched-task run — {} sched task(s) over one session",
        n_sched_tasks
    );

    // Shared shutdown flag — boot thread sets it; sched tasks poll it.
    let shutdown = Arc::new(AtomicBool::new(false));
    // phase-521 W6 — a sched task parks in `spin_once` until its next deadline or
    // arrival, so the flag alone no longer ends it: the boot thread cancels
    // every live sched task executor (which posts its wake object) after raising it.
    let sched_task_live = Arc::new(SchedTaskLiveSet::new(n_sched_tasks));
    // Issue 1733 — held across each spawned sched task's open + `setup`, so no two
    // sched tasks declare on the shared session at once (the boot sched task's setup has
    // already returned above). Every RTOS runner serializes by chaining its
    // spawns (issue 0144) and the Linux Rust runner by this same gate (issue
    // 0447); this runner spawned every sched task at once and let their setups
    // race, through `&mut` aliases of ONE backend session.
    let setup_gate = Arc::new(nros_node::executor::SchedTaskSetupGate::new());

    // phase-359 W10 — one PLATFORM TASK per non-boot sched task, not one
    // `std::thread`.
    //
    // Two fields this API documented as ignored now take effect, because the
    // ABI's task attribute carries them and `std::thread` did not: `priority`
    // (documented "advisory ... raw POSIX nice-level adjustment", applied by
    // nobody) and `stack_bytes` ("informational on native — `std::thread`
    // manages the stack"). A C++ author declaring a sched task priority was writing a
    // number the native runtime dropped on the floor.
    //
    // Application stays BEST-EFFORT: the POSIX port sets the policy after
    // create and treats a refusal — the usual case on Linux without
    // `CAP_SYS_NICE` — as success, so an unprivileged run behaves exactly as
    // it did before.
    let mut sched_tasks: Vec<nros_platform::task::PlatformTask> =
        Vec::with_capacity(n_sched_tasks - 1);
    for (i, sched_task) in sched_task_slice.iter().enumerate().skip(1) {
        let sched_task_name = if sched_task.name.is_null() {
            String::new()
        } else {
            unsafe { core::ffi::CStr::from_ptr(sched_task.name) }
                .to_string_lossy()
                .into_owned()
        };
        let ctx = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(NativeSchedTaskCtx {
            shutdown: Arc::clone(&shutdown),
            setup_gate: Arc::clone(&setup_gate),
            live: Arc::clone(&sched_task_live),
            slot: i,
            n_groups: sched_task.n_groups,
            groups: sched_task.groups as usize,
            session: session_handle,
            // Block `i` of the caller's storage (issue 1597).
            storage: storage.wrapping_add(i * storage_stride) as usize,
            setup: sched_task.setup,
            domain_id,
            name: sched_task_name.clone(),
        }));
        // The port copies what it keeps, but the pointer must be valid FOR the
        // call, so the CString outlives it here. A short prefix, because a
        // kernel keeps few bytes of a thread name (Linux and FreeRTOS's default
        // both 15): `nros-sched-task-` alone filled them, so every sched task
        // read the same in `ps -L`, gdb and the boot census.
        let task_name = alloc::ffi::CString::new(alloc::format!(
            "nros-{}",
            ::nros::thread_name::label(&sched_task_name)
        ))
        .unwrap_or_else(|_| c"nros-task".into());
        // SAFETY: `ctx` stays live until the trampoline reclaims it — on the
        // spawned task, after its loop exits.
        let spawned = unsafe {
            nros_platform::task::PlatformTask::spawn_with(
                native_sched_task_trampoline,
                ctx as *mut c_void,
                task_name.as_ptr(),
                sched_task.stack_bytes,
                sched_task.priority,
            )
        };
        match spawned {
            Some(task) => sched_tasks.push(task),
            None => {
                crate::cpp_diag!(
                    "nros: failed to spawn sched task '{sched_task_name}' — sched task will not run"
                );
                // SAFETY: nothing was spawned, so nothing else owns this.
                drop(unsafe { alloc::boxed::Box::from_raw(ctx) });
            }
        }
    }

    // Boot thread spin loop (sched_task[0] on the owning executor).
    //
    // phase-521 W6 (RFC-0113 D2) — the loop parks: `spin_once` waits on the
    // executor's wake object until its next deadline or arrival, bounded by
    // the executor's entry budget. It used to spin with a 10 ms bound and then
    // sleep the sched task's `spin_period_us`, so an arrival during the sleep waited
    // for the period and an idle sched task woke at that rate for nothing. The
    // period is no longer a cadence here; a bounded run
    // (`NROS_ENTRY_SPIN_MS`) clamps the last park to what remains.
    let bound_ms: u64 = entry_spin_ms();
    let start_ns = nros_cpp_time_ns();
    let mut ret = 0i32;
    loop {
        // Issue 1732 — the guard's flag ends the boot spin; the sched tasks are then
        // stopped and joined and the session closed below, as on a bounded run.
        if nros_platform::termination::requested() {
            nros_log::log_info!(
                nros_log::get_logger("nros_cpp"),
                "nros: termination signal received; closing the RMW session"
            );
            break;
        }
        let mut budget_ms = unsafe { nros_cpp_entry_spin_budget_ms(sptr) };
        if bound_ms != 0 {
            let elapsed_ms = (nros_cpp_time_ns() - start_ns) / 1_000_000;
            if elapsed_ms >= bound_ms {
                break;
            }
            budget_ms = budget_ms.min((bound_ms - elapsed_ms).min(i32::MAX as u64) as i32);
        }
        let last = unsafe { nros_cpp_spin_once(sptr, budget_ms) };
        if last != NROS_CPP_RET_OK {
            ret = last as i32;
            break;
        }
    }

    // Signal all sched tasks to exit, end their parks, and wait for them.
    shutdown.store(true, Ordering::SeqCst);
    sched_task_live.cancel_all();
    for t in sched_tasks {
        t.join();
    }

    // Close the primary (session-owning) executor.
    unsafe { nros_cpp_fini(sptr) };
    ret
}

/// phase-521 W6 — the spawned sched tasks' executors, so shutdown can end their parks.
///
/// A sched task registers its executor once it is open and unregisters it before
/// dropping it; the boot thread cancels every registered one after raising
/// the shutdown flag. One lock over the slots keeps a cancel from reaching an
/// executor its sched task is dropping: the sched task unregisters under it, so a cancel
/// either finishes first or finds the slot empty.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
struct SchedTaskLiveSet {
    lock: core::sync::atomic::AtomicBool,
    slots: alloc::vec::Vec<core::sync::atomic::AtomicUsize>,
}

#[cfg(all(feature = "rmw-cffi", feature = "env"))]
impl SchedTaskLiveSet {
    fn new(n: usize) -> Self {
        Self {
            lock: core::sync::atomic::AtomicBool::new(false),
            slots: (0..n)
                .map(|_| core::sync::atomic::AtomicUsize::new(0))
                .collect(),
        }
    }

    fn with_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        use core::sync::atomic::Ordering;
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        let r = f();
        self.lock.store(false, Ordering::Release);
        r
    }

    fn register(&self, slot: usize, exec: *mut c_void) {
        use core::sync::atomic::Ordering;
        self.with_lock(|| self.slots[slot].store(exec as usize, Ordering::Relaxed));
    }

    fn unregister(&self, slot: usize) {
        use core::sync::atomic::Ordering;
        self.with_lock(|| self.slots[slot].store(0, Ordering::Relaxed));
    }

    fn cancel_all(&self) {
        use core::sync::atomic::Ordering;
        self.with_lock(|| {
            for slot in &self.slots {
                let exec = slot.load(Ordering::Relaxed);
                if exec != 0 {
                    // SAFETY: registered by its sched task while open, and the sched task
                    // unregisters under this lock before dropping it.
                    let _ = unsafe { nros_cpp_executor_cancel(exec as *mut c_void) };
                }
            }
        });
    }
}

/// What one spawned sched task receives, in place of a closure's captures — the entry
/// crosses C as `*mut c_void`.
///
/// `groups` and `session` are held as `usize` for the same reason the previous
/// ~~`SendUsize`~~ wrapper existed: raw pointers are not `Send`, and this value
/// moves to another task.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
struct NativeSchedTaskCtx {
    shutdown: alloc::sync::Arc<core::sync::atomic::AtomicBool>,
    /// Issue 1733 — the runner's one setup gate, shared by every spawned sched task.
    setup_gate: alloc::sync::Arc<nros_node::executor::SchedTaskSetupGate>,
    /// phase-521 W6 — where this sched task registers its executor so the boot
    /// thread can cancel its park at shutdown, and its slot there.
    live: alloc::sync::Arc<SchedTaskLiveSet>,
    slot: usize,
    n_groups: usize,
    groups: usize,
    session: usize,
    /// Issue 1597 — this sched task's block of the entry's executor storage.
    storage: usize,
    setup: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    domain_id: u32,
    name: alloc::string::String,
}

/// One sched task's loop, as a platform-task entry.
///
/// # Safety
/// `arg` must be the `Box<NativeSchedTaskCtx>` raw pointer the spawn site created,
/// passed exactly once.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
unsafe extern "C" fn native_sched_task_trampoline(arg: *mut c_void) -> *mut c_void {
    use core::sync::atomic::Ordering;

    // SAFETY: the caller's contract — this task is the only consumer of the
    // pointer, and reclaiming it here is what frees the context when the loop
    // exits.
    let ctx = unsafe { alloc::boxed::Box::from_raw(arg as *mut NativeSchedTaskCtx) };
    let sched_task_name = &ctx.name;

    // Open borrowed executor (shares the session — does NOT open a new RMW
    // session and does NOT close it on drop).
    let sh = ctx.session as *mut c_void;
    let groups_ptr = ctx.groups as *const *const c_char;

    // Issue 1597 — the caller's block, never this task's stack.
    let tptr = ctx.storage as *mut c_void;
    // Issue 1733 — everything from the open to the end of `setup` touches the
    // shared session's mutable state, so it is one critical section. Dropped
    // on every exit path below (a failed open or setup included), before the
    // spin loop, which stays concurrent.
    let setup_guard = ctx.setup_gate.enter();
    let rc =
        unsafe { nros_cpp_executor_open_over_session(sh, core::ptr::null(), ctx.domain_id, tptr) };
    if rc != NROS_CPP_RET_OK {
        crate::cpp_diag!(
            "nros: sched task '{sched_task_name}' FAILED to open its borrowed executor (rc={rc}) — sched task will not run"
        );
        return core::ptr::null_mut();
    }

    // Gate to this sched task's callback groups.
    if !groups_ptr.is_null() && ctx.n_groups > 0 {
        unsafe { nros_cpp_executor_set_active_groups(tptr, groups_ptr, ctx.n_groups) };
    }

    // Run setup (creates + configures nodes for this sched task).
    if let Some(setup) = ctx.setup {
        let setup_rc = unsafe { setup(tptr) };
        if setup_rc != 0 {
            crate::cpp_diag!(
                "nros: sched task '{sched_task_name}' setup FAILED (rc={setup_rc}) — sched task will not run"
            );
            // Drop borrowed executor (no session close).
            unsafe { core::ptr::drop_in_place(tptr as *mut CppContext) };
            return core::ptr::null_mut();
        }
    }
    drop(setup_guard);

    // phase-521 W6 — park until the next deadline or arrival, as the boot
    // thread does, until shutdown. Registered first, then the flag is read,
    // so a shutdown raised before the registration is seen by the loop and
    // one raised after it cancels this park.
    ctx.live.register(ctx.slot, tptr);
    while !ctx.shutdown.load(Ordering::SeqCst) {
        let budget_ms = unsafe { nros_cpp_entry_spin_budget_ms(tptr) };
        let rc = unsafe { nros_cpp_spin_once(tptr, budget_ms) };
        if rc != NROS_CPP_RET_OK {
            crate::cpp_diag!(
                "nros: sched task '{sched_task_name}' spin_once returned rc={rc} — sched task loop EXITING"
            );
            break;
        }
    }
    ctx.live.unregister(ctx.slot);

    // Drop borrowed executor in place (does NOT close the shared session).
    unsafe { core::ptr::drop_in_place(tptr as *mut CppContext) };
    core::ptr::null_mut()
}

/// One core executor backing a generated entry hands a
/// level runner, `nros_sched_task_backing_t`'s layout (`<rclc/detail/main.h>`).
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
#[repr(C)]
pub struct NativeSchedTaskBackingC {
    pub backing: *mut c_void,
    pub bytes: usize,
}

/// phase-509 P10 -- the calling thread's identity for the executor's lock
/// (`pthread_self`): equal on one thread, distinct across live threads.
#[cfg(all(feature = "rmw-cffi", feature = "env", unix))]
unsafe extern "C" fn native_thread_id() -> usize {
    unsafe extern "C" {
        fn pthread_self() -> usize;
    }
    // SAFETY: `pthread_self` takes nothing and never fails.
    unsafe { pthread_self() }
}

/// What one spawned level's worker receives (the entry crosses C as
/// `*mut c_void`).
#[cfg(all(feature = "rmw-cffi", feature = "env", unix))]
struct NativeLevelCtx {
    shutdown: alloc::sync::Arc<core::sync::atomic::AtomicBool>,
    /// 0 = setup running, 1 = set up, 2 = failed (its code in `setup_rc`).
    state: alloc::sync::Arc<core::sync::atomic::AtomicU8>,
    setup_rc: alloc::sync::Arc<core::sync::atomic::AtomicI32>,
    scheduler: usize,
    level: u8,
    name: alloc::ffi::CString,
    stack_bytes: usize,
    n_groups: usize,
    groups: usize,
    setup: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    /// Issue 2018 -- the level's row (`*const NativeSchedTaskSpecC`, the entry's
    /// static table), for its policy.
    spec: usize,
    /// Issue 2066 -- set once the spawner's `spawn_with` returned. The
    /// platform spawn re-applies the row's SCHED_FIFO priority to the new
    /// thread after `pthread_create`; a SCHED_DEADLINE reservation the level
    /// set before that is overwritten, and the level then runs with no budget
    /// at all (the executor deferred to the kernel). The level waits for this
    /// before it asks the kernel for its reservation.
    spawned: alloc::sync::Arc<core::sync::atomic::AtomicBool>,
}

/// Issue 2018 (RFC-0108 As-built) -- the level's own sched context from its
/// row's policy, on the registering level. `kernel` says the kernel enforces
/// the row's budget on the level's thread (Linux `SCHED_DEADLINE`), so the
/// executor does not enforce it again; otherwise the executor does, with the
/// same numbers. Says which.
///
/// # Safety
/// `sched` is the runner's scheduler; `t` a row of the entry's table.
#[cfg(all(feature = "rmw-cffi", feature = "env", unix))]
unsafe fn native_level_sched_policy(sched: *mut c_void, t: &NativeSchedTaskSpecC, kernel: bool) {
    let mut sc: u8 = 0;
    let rc = unsafe {
        nros_cpp_level_set_sched_policy(
            sched,
            t.sched_task_class,
            t.period_us,
            t.budget_us,
            t.deadline_us,
            t.deadline_policy,
            u8::from(kernel),
            &mut sc,
        )
    };
    let name = if t.name.is_null() {
        alloc::string::String::from("?")
    } else {
        unsafe { core::ffi::CStr::from_ptr(t.name) }
            .to_string_lossy()
            .into_owned()
    };
    if rc != NROS_CPP_RET_OK {
        crate::cpp_diag!(
            "nros: level `{name}` sched context not created (rc={rc}): it runs on the default"
        );
        return;
    }
    if sc != 0 && t.budget_us != 0 && t.period_us != 0 {
        crate::cpp_info!(
            "nros: level budget sched_task=`{name}` {}us/{}us enforced by the {}",
            t.budget_us,
            t.period_us,
            if kernel { "KERNEL" } else { "EXECUTOR" }
        );
    }
}

/// One spawned level's worker: open the level over the core's scheduler,
/// run its setup on the core's ONE executor, report, then work its band.
///
/// # Safety
/// `arg` is the `Box<NativeLevelCtx>` the spawn site created, passed once.
#[cfg(all(feature = "rmw-cffi", feature = "env", unix))]
unsafe extern "C" fn native_level_trampoline(arg: *mut c_void) -> *mut c_void {
    use core::sync::atomic::Ordering;
    // SAFETY: the caller's contract.
    let ctx = unsafe { alloc::boxed::Box::from_raw(arg as *mut NativeLevelCtx) };
    let sched = ctx.scheduler as *mut c_void;
    let fail = |rc: i32| {
        ctx.setup_rc.store(rc, Ordering::SeqCst);
        ctx.state.store(2, Ordering::SeqCst);
    };
    let rc = unsafe { nros_cpp_level_open(sched, ctx.level, ctx.name.as_ptr(), ctx.stack_bytes) };
    let owner = unsafe { nros_cpp_scheduler_owner(sched) };
    if rc != NROS_CPP_RET_OK || owner.is_null() {
        fail(if rc != NROS_CPP_RET_OK {
            rc
        } else {
            NROS_CPP_RET_ERROR
        });
        return core::ptr::null_mut();
    }
    let groups = ctx.groups as *const *const c_char;
    if !groups.is_null() && ctx.n_groups > 0 {
        unsafe { nros_cpp_executor_set_active_groups(owner, groups, ctx.n_groups) };
    }
    // Issue 2018 -- the kernel's reservation on this level's thread, then the
    // level's own context, which defers to the kernel when it took the budget.
    // SAFETY: `spec` is a row of the entry's static table.
    if let Some(t) = unsafe { (ctx.spec as *const NativeSchedTaskSpecC).as_ref() } {
        // Issue 2066 -- not before the spawner's priority write: it would
        // replace the reservation with SCHED_FIFO. A sleep, not a spin: under
        // SCHED_FIFO on one CPU a spinning level starves its spawner.
        while !ctx.spawned.load(Ordering::Acquire) {
            platform_sleep_us(100);
        }
        // SAFETY: the strings are the row's, NUL-terminated or null.
        let kernel = unsafe {
            nros_platform::sched::apply_current_deadline(
                ctx.name.as_ptr(),
                t.sched_task_class,
                t.budget_us,
                t.period_us,
                t.deadline_us,
            )
        };
        unsafe { native_level_sched_policy(sched, t, kernel) };
    }
    if let Some(setup) = ctx.setup {
        let rc = unsafe { setup(owner) };
        if rc != 0 {
            fail(rc);
            return core::ptr::null_mut();
        }
    }
    ctx.state.store(1, Ordering::SeqCst);
    // phase-521 W6 (RFC-0113 D2) -- the entry budget, not the period: the
    // park already ends at the band's next timer or an arrival in its band,
    // and passing the period woke an idle level once a period. The runner
    // wakes every level when it stops them (`native_wake_all_levels`).
    // SAFETY: `owner` is the scheduler's live context handle.
    let budget_ms = unsafe { nros_cpp_entry_spin_budget_ms(owner) };
    while !ctx.shutdown.load(Ordering::Relaxed) {
        // Parks (the lock released) until its band's next timer, an arrival
        // in its band, or the budget; then runs its band's ready callbacks.
        let _ = unsafe { nros_cpp_level_spin_once(sched, ctx.level, budget_ms) };
    }
    core::ptr::null_mut()
}

/// Place zenoh-pico's transport tasks in the Linux plan's transport band,
/// above every sched task, BEFORE the session opens: the same decision the
/// Rust board makes (`nros::transport_band`), reached through a weak
/// reference because this crate cannot see which backend the image links.
/// Without it the levels run `SCHED_FIFO` over a `SCHED_OTHER` transport and
/// preempt the link they publish over.
#[cfg(all(feature = "rmw-cffi", feature = "env", target_os = "linux"))]
fn native_place_transport(sched_tasks: &[NativeSchedTaskSpecC]) {
    unsafe extern "C" {
        fn nros_cpp_native_set_transport_priority(priority: u32) -> i32;
    }
    let max = sched_tasks.iter().map(|t| t.priority).max().unwrap_or(0);
    ::nros::transport_band::place(
        max,
        // SAFETY: a plain C call; NULL-checks its weak reference itself.
        |p| unsafe { nros_cpp_native_set_transport_priority(p) } != 0,
        |line| crate::cpp_info!("{line}"),
    );
}

/// The native LEVEL
/// runner a generated hosted entry calls (`LinuxBoard::run_levels`): each
/// row of `sched_tasks` is one level, placed by its urgency among the rows (POSIX
/// `SCHED_FIFO`, bigger is more urgent). The core's ONE executor is block 0
/// of `executor_storage`, carved from `backings[0]` when the build sizes its
/// levels (else inline); it carries the POSIX port's recursive
/// `PTHREAD_PRIO_INHERIT` mutex and `pthread_self` as its lock, and every
/// level but the least urgent is a worker thread over it (one platform task,
/// at its row's priority, best effort without `CAP_SYS_NICE`). The least
/// urgent level is adopted on the calling thread: it owns the session, drives
/// the transport and keeps `$NROS_ENTRY_SPIN_MS` and the termination guard.
///
/// Setups run one at a time, the adopted level's first, each spawned level
/// started only once the one before it has set up. A
/// setup that fails FAILS THE BOOT: the
/// level and code are logged, every level started so far is stopped and
/// joined, the session is closed and the code returned, so the process exits
/// with it. `task_memory` must be NULL (a host thread's stack is the
/// process's to map); `scheduler_backing` is the entry's
/// `NROS_CPP_SCHEDULER_BACKING_SIZE_0` static, or NULL for one from the heap.
///
/// # Safety
/// As [`nros_board_native_run_sched_tasks_in`], plus: `backings` is NULL or one
/// element; `scheduler_backing` NULL or `scheduler_bytes` writable bytes that
/// outlive the call.
#[cfg(all(feature = "rmw-cffi", feature = "env", unix))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_board_native_run_levels_in(
    locator: *const c_char,
    domain_id: u8,
    session_name: *const c_char,
    node_namespace: *const c_char,
    sched_tasks: *const NativeSchedTaskSpecC,
    n_sched_tasks: usize,
    executor_storage: *mut c_void,
    storage_stride: usize,
    backings: *const NativeSchedTaskBackingC,
    task_memory: *const c_void,
    scheduler_backing: *mut c_void,
    scheduler_bytes: usize,
) -> i32 {
    use alloc::{sync::Arc, vec::Vec};
    use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

    unsafe extern "C" {
        fn nros_platform_mutex_rec_init(m: *mut c_void) -> i8;
        fn nros_platform_mutex_rec_lock(m: *mut c_void) -> i8;
        fn nros_platform_mutex_rec_unlock(m: *mut c_void) -> i8;
        fn nros_platform_mutex_rec_storage_size() -> usize;
    }

    if sched_tasks.is_null() || n_sched_tasks == 0 || !task_memory.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    if n_sched_tasks > usize::from(NROS_CPP_MAX_LEVELS) {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    // A census counts what the setups CREATE, on one executor and no thread:
    // the sched task runner's census arm is exactly that.
    if census_out_path().is_some() {
        return unsafe {
            nros_board_native_run_sched_tasks_in(
                locator,
                domain_id,
                session_name,
                node_namespace,
                sched_tasks,
                n_sched_tasks,
                executor_storage,
                storage_stride,
            )
        };
    }
    let chk = nros_cpp_executor_storage_check(executor_storage, storage_stride);
    if chk != NROS_CPP_RET_OK {
        return chk;
    }
    let sched_task_slice = unsafe { core::slice::from_raw_parts(sched_tasks, n_sched_tasks) };
    let name_resolved: &core::ffi::CStr = if session_name.is_null() {
        c"node"
    } else {
        let s = unsafe { core::ffi::CStr::from_ptr(session_name) };
        if s.is_empty() { c"node" } else { s }
    };
    let ns_resolved: *const c_char = unsafe { optional_cstr_arg(node_namespace) };
    install_termination_guard();

    // Each row's level: its urgency among the rows, POSIX bigger-is-urgent.
    let stride = core::mem::size_of::<NativeSchedTaskSpecC>();
    let level_of = |i: usize| -> u8 {
        let l = unsafe {
            nros_cpp_sched_task_level(
                &sched_task_slice[0].priority,
                stride,
                n_sched_tasks,
                i,
                false,
            )
        };
        l.max(0) as u8
    };
    // The adopted level is the least urgent one (issue 0636: an owner that
    // outranks its peers and then spins starves them).
    let boot = (0..n_sched_tasks)
        .max_by_key(|&i| (level_of(i), i))
        .unwrap_or(0);

    // The core's one executor.
    let sptr = executor_storage;
    // The transport's band, before the open creates its tasks.
    #[cfg(target_os = "linux")]
    native_place_transport(sched_task_slice);
    // Issue 2714 -- the environment wins over the stated values, and says so;
    // RFC-0140 D9 -- the stated backend too.
    unsafe { warn_env_overrides_stated_identity(locator, domain_id, core::ptr::null()) };
    let rc = unsafe {
        match backings.as_ref() {
            Some(b) => nros_cpp_init_levels(
                stated_locator(locator),
                domain_id,
                name_resolved.as_ptr(),
                ns_resolved,
                sptr,
                b.backing,
                b.bytes,
            ),
            None => nros_cpp_init(
                stated_locator(locator),
                domain_id,
                name_resolved.as_ptr(),
                ns_resolved,
                sptr,
            ),
        }
    };
    if rc != NROS_CPP_RET_OK {
        return rc;
    }
    let fini = |code: i32| -> i32 {
        unsafe { nros_cpp_fini(sptr) };
        code
    };

    // Its lock, before a second thread can reach it: the POSIX port's
    // recursive priority-inheriting mutex, and the thread identity, so each
    // pass releases it around its callbacks and its park. One level needs
    // neither. The mutex lives as long as the process.
    if n_sched_tasks > 1 {
        let words = unsafe { nros_platform_mutex_rec_storage_size() }
            .div_ceil(8)
            .max(1);
        let m: &'static mut [u64] = alloc::boxed::Box::leak(alloc::vec![0u64; words].into());
        let mp = m.as_mut_ptr() as *mut c_void;
        if unsafe { nros_platform_mutex_rec_init(mp) } != 0
            || unsafe {
                nros_cpp_executor_set_lock(
                    sptr,
                    nros_platform_mutex_rec_lock,
                    nros_platform_mutex_rec_unlock,
                    mp,
                )
            } != NROS_CPP_RET_OK
            || unsafe { nros_cpp_executor_set_thread_id(sptr, native_thread_id) } != NROS_CPP_RET_OK
        {
            crate::cpp_diag!("nros: native run_levels: the executor lock was not installed");
            return fini(NROS_CPP_RET_ERROR);
        }
    }

    // The core's scheduler: the entry's static, or one from the heap.
    let n_levels = n_sched_tasks as u8;
    let mut heap_sched: Vec<u64> = Vec::new();
    let (sb, sbytes) = if scheduler_backing.is_null() {
        let bytes = nros_cpp_scheduler_backing_size(n_levels);
        heap_sched.resize(bytes.div_ceil(8), 0);
        (heap_sched.as_mut_ptr() as *mut c_void, bytes)
    } else {
        (scheduler_backing, scheduler_bytes)
    };
    let sched = unsafe { nros_cpp_scheduler_open(0, n_levels, sptr, sb, sbytes) };
    if sched.is_null() {
        return fini(NROS_CPP_RET_INVALID_ARGUMENT);
    }

    // The adopted level: seat it, gate it, set it up on this thread.
    let bt = &sched_task_slice[boot];
    if unsafe { nros_cpp_level_adopt(sched, level_of(boot), sptr, 0, bt.name) } != NROS_CPP_RET_OK {
        return fini(NROS_CPP_RET_ERROR);
    }
    if !bt.groups.is_null() && bt.n_groups > 0 {
        unsafe { nros_cpp_executor_set_active_groups(sptr, bt.groups, bt.n_groups) };
    }
    // Issue 2018 -- the adopted level owns the session and drives the
    // transport, so it gets no kernel reservation (a throttled owner stalls
    // every level's I/O, issue 0246's shape); its context's budget, if any,
    // is the executor's, which gates only its own callbacks.
    unsafe { native_level_sched_policy(sched, bt, false) };
    let sched_task_name = |t: &NativeSchedTaskSpecC| -> alloc::string::String {
        if t.name.is_null() {
            alloc::string::String::from("?")
        } else {
            unsafe { core::ffi::CStr::from_ptr(t.name) }
                .to_string_lossy()
                .into_owned()
        }
    };
    if let Some(setup) = bt.setup {
        let rc = unsafe { setup(sptr) };
        if rc != 0 {
            crate::cpp_diag!(
                "nros: level {} (`{}`) setup failed (rc={rc}): failing the boot",
                level_of(boot),
                sched_task_name(bt)
            );
            return fini(rc);
        }
    }

    // Every other level, one at a time, each started once the last has set
    // up: a worker thread over the core's executor.
    let shutdown = Arc::new(AtomicBool::new(false));
    let mut workers: Vec<nros_platform::task::PlatformTask> = Vec::with_capacity(n_sched_tasks - 1);
    let stop = |workers: Vec<nros_platform::task::PlatformTask>| {
        shutdown.store(true, Ordering::Relaxed);
        // phase-521 W6 -- end every level's park, so each sees the flag now
        // rather than at its next deadline.
        // SAFETY: `sptr` is the live owning context.
        unsafe { native_wake_all_levels(sptr) };
        for w in workers {
            w.join();
        }
    };
    for (i, t) in sched_task_slice.iter().enumerate() {
        if i == boot {
            continue;
        }
        let state = Arc::new(AtomicU8::new(0));
        let setup_rc = Arc::new(AtomicI32::new(0));
        let born = Arc::new(core::sync::atomic::AtomicBool::new(false));
        let name = sched_task_name(t);
        let ctx = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(NativeLevelCtx {
            shutdown: Arc::clone(&shutdown),
            state: Arc::clone(&state),
            setup_rc: Arc::clone(&setup_rc),
            scheduler: sched as usize,
            level: level_of(i),
            name: alloc::ffi::CString::new(name.clone()).unwrap_or_else(|_| c"level".into()),
            stack_bytes: t.stack_bytes,
            n_groups: t.n_groups,
            groups: t.groups as usize,
            setup: t.setup,
            spec: t as *const NativeSchedTaskSpecC as usize,
            spawned: Arc::clone(&born),
        }));
        // `nros-<level>`, short for the reason the sched-task spawn above gives.
        let task_name =
            alloc::ffi::CString::new(alloc::format!("nros-{}", ::nros::thread_name::label(&name)))
                .unwrap_or_else(|_| c"nros-level".into());
        // SAFETY: `ctx` is reclaimed by the trampoline, on the spawned task.
        let spawned = unsafe {
            nros_platform::task::PlatformTask::spawn_with(
                native_level_trampoline,
                ctx as *mut c_void,
                task_name.as_ptr(),
                t.stack_bytes,
                t.priority,
            )
        };
        let Some(task) = spawned else {
            // SAFETY: nothing was spawned, so nothing else owns it.
            drop(unsafe { alloc::boxed::Box::from_raw(ctx) });
            crate::cpp_diag!(
                "nros: level {} (`{name}`) did not start: failing the boot",
                level_of(i)
            );
            stop(workers);
            return fini(NROS_CPP_RET_ERROR);
        };
        born.store(true, Ordering::Release);
        workers.push(task);
        while state.load(Ordering::SeqCst) == 0 {
            platform_sleep_us(1_000);
        }
        if state.load(Ordering::SeqCst) == 2 {
            let rc = setup_rc.load(Ordering::SeqCst);
            crate::cpp_diag!(
                "nros: level {} (`{name}`) setup failed (rc={rc}): failing the boot",
                level_of(i)
            );
            stop(workers);
            return fini(rc);
        }
    }
    crate::cpp_info!("nros: multi-level run — {n_sched_tasks} level(s) over one executor");
    // Every level is up and has adopted its priority; the transport tasks
    // were created at session open. One reader, shared with the Rust board.
    #[cfg(target_os = "linux")]
    ::nros::task_census::report(|line| crate::cpp_info!("{line}"));

    // The adopted level's loop, bounded as the sched task runner's.
    let bound_ms: u64 = entry_spin_ms();
    let start_ns = nros_cpp_time_ns();
    // phase-521 W6 (RFC-0113 D2) -- the entry budget, capped by a bounded
    // run's remainder; a termination signal posts the wake object this parks
    // on.
    // SAFETY: `sptr` is the live owning context.
    let budget_ms = unsafe { nros_cpp_entry_spin_budget_ms(sptr) };
    let mut ret = 0i32;
    loop {
        if nros_platform::termination::requested() {
            nros_log::log_info!(
                nros_log::get_logger("nros_cpp"),
                "nros: termination signal received; closing the RMW session"
            );
            break;
        }
        let spin_ms = if bound_ms == 0 {
            budget_ms
        } else {
            let elapsed_ms = (nros_cpp_time_ns() - start_ns) / 1_000_000;
            (bound_ms
                .saturating_sub(elapsed_ms)
                .min(budget_ms.max(0) as u64)) as i32
        };
        let last = unsafe { nros_cpp_spin_once(sptr, spin_ms) };
        if last != NROS_CPP_RET_OK {
            ret = last;
            break;
        }
        if bound_ms != 0 && (nros_cpp_time_ns() - start_ns) / 1_000_000 >= bound_ms {
            break;
        }
    }
    stop(workers);
    drop(heap_sched);
    fini(ret)
}

/// phase-521 W6 -- wake every worker parked over the context's executor (each
/// level's and the owner's own), for a level runner that is stopping them.
///
/// # Safety
/// `handle` is a live context handle or NULL.
#[cfg(all(feature = "rmw-cffi", feature = "env", unix))]
unsafe fn native_wake_all_levels(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let ctx = handle as *mut CppContext;
    // SAFETY: as `nros_cpp_entry_spin_budget_ms`: the tag first, then the
    // executor pointer written once at open; the wake is lock-free.
    if unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).tag)) } != CPP_CONTEXT_TAG {
        return;
    }
    let exec =
        unsafe { core::ptr::read(core::ptr::addr_of!((*ctx).executor) as *const *mut CppExecutor) };
    if let Some(exec) = unsafe { exec.as_ref() } {
        exec.wake_all_workers();
    }
}

/// Sleep through the platform ABI, like every other pacing site in the tree
/// since phase-359 W10.
#[cfg(all(feature = "rmw-cffi", feature = "env"))]
fn platform_sleep_us(us: u64) {
    unsafe extern "C" {
        fn nros_platform_sleep_us(us: usize);
    }
    // SAFETY: a bare pacing call with no pointer arguments, guaranteed by
    // whichever port linked the image.
    unsafe { nros_platform_sleep_us(us as usize) }
}

/// Get current monotonic time in nanoseconds.
///
/// Used by `nros::Future::wait()` (header-side) to budget its spin loop by
/// wall-clock rather than iteration count, so that an early-returning
/// `spin_once` on a signaled condvar doesn't collapse the nominal timeout
/// into microseconds.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_time_ns() -> u64 {
    // RFC-0073 / phase-352: the platform clock IS nanoseconds now, so this
    // stopped scaling microseconds up (phase-243 had to, and the extra zeros
    // were never real precision).
    //
    // phase-359 W10 — ONE implementation. The `std` arm kept its own epoch in a
    // `OnceLock<Instant>`, so a hosted image and a target image answered "what
    // time is it" from different clocks, and `nros::Future::wait()` — the
    // caller this exists for — budgeted its spin against whichever one the
    // build happened to have.
    //
    // Reached through the C symbol rather than
    // `<nros_platform::ConcretePlatform as PlatformClock>`: `ConcretePlatform`
    // exists only when a `platform-*` feature is selected, which made this
    // crate uncompilable in its own default configuration once phase-361 W3
    // stopped defaulting to `std` — a bare `cargo check -p nros-cpp` died on a
    // type that is really a LINK-time fact, not a compile-time one. Every port
    // exports this symbol through the same contract the wake primitives rely
    // on, which is how `nros-node` and `nros-c` reach the same clock.
    unsafe extern "C" {
        fn nros_platform_clock_ns() -> u64;
    }
    // SAFETY: bare query of the platform's monotonic ns counter; the symbol is
    // guaranteed by whichever platform port linked the binary.
    unsafe { nros_platform_clock_ns() }
}

// ============================================================================
// Helpers
// ============================================================================

/// Report a sched task (level) setup that failed: the generated
/// entry's setup wrapper calls this with the sched task's name, the node it was
/// building (`NULL` when it failed before its first node: the monitor
/// install) and the code it returns, BEFORE handing the code to the runner,
/// which then fails the boot (a level runner does not park a level whose
/// setup failed). Logged at error level on the
/// `nros_cpp` logger, the channel every other setup refusal uses.
///
/// # Safety
/// `sched_task` and `node` are NULL or NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_report_setup_failure(
    sched_task: *const c_char,
    node: *const c_char,
    rc: i32,
) {
    // GitHub #7629 -- a NULL `sched_task` is the image's one setup (no sched
    // task table): the generated entry names the node whose component's
    // configure failed, which until then ended the boot at "component setup
    // failed with code N" with no line saying which component.
    let node = unsafe { cstr_to_str(node) };
    match (unsafe { cstr_to_str(sched_task) }, node) {
        (Some(task), Some(node)) => {
            cpp_diag!("setup of sched task `{task}` failed at node `{node}` (rc={rc})")
        }
        (Some(task), None) => {
            cpp_diag!("setup of sched task `{task}` failed before its first node (rc={rc})")
        }
        (None, Some(node)) => {
            cpp_diag!("setup failed at node `{node}`: its component's configure returned {rc}")
        }
        (None, None) => cpp_diag!("setup failed (rc={rc})"),
    }
}

/// Convert a C null-terminated string to a `&str`.
///
/// Returns `None` if the pointer is null or the bytes are not valid UTF-8.
pub(crate) unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // Find null terminator
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
            if len > 4096 {
                return None; // safety bound
            }
        }
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    core::str::from_utf8(bytes).ok()
}

#[cfg(test)]
mod stack_headroom_derivation_tests {
    use super::derive_min_stack_headroom;

    /// A sched task that declares no stack size has made no claim the board can turn
    /// into a bound, so the rule must stay OFF — `0` is the rule's own
    /// "no declaration" sentinel.
    #[test]
    fn an_undeclared_stack_derives_no_bound() {
        assert_eq!(derive_min_stack_headroom(0), 0);
    }

    /// The bound is a fixed fraction of the stack the thread was actually
    /// created with.
    #[test]
    fn the_bound_is_an_eighth_of_the_declared_stack() {
        assert_eq!(derive_min_stack_headroom(32_768), 4_096);
        assert_eq!(derive_min_stack_headroom(8_192), 1_024);
    }

    /// The derived bound must leave the great majority of the stack usable —
    /// a bound that a healthy sched task trips is noise, and noise gets muted.
    #[test]
    fn the_bound_leaves_most_of_the_stack_usable() {
        let stack = 32_768;
        let bound = derive_min_stack_headroom(stack);
        assert!(
            bound * 4 < stack,
            "a bound of {bound} on a {stack}-byte stack reserves too much"
        );
    }

    /// A stack too small to yield a whole byte of bound derives nothing rather
    /// than rounding up into a bound larger than the stack itself.
    #[test]
    fn a_stack_smaller_than_the_divisor_derives_no_bound() {
        assert_eq!(derive_min_stack_headroom(4), 0);
    }
}

#[cfg(test)]
mod dispatch_guard_tests {
    use super::*;

    /// Issue 0290 — the guard is what makes a blocking C++ helper refuse to
    /// re-enter the executor from inside a callback. First entry succeeds;
    /// a nested entry while the first is live returns `None`, which the
    /// callers translate into `NROS_CPP_RET_REENTRANT`.
    #[test]
    fn entering_marks_dispatching_and_dropping_clears_it() {
        let mut flag = false;
        {
            let _outer = DispatchGuard::enter(&mut flag).expect("first entry must succeed");
            // `flag` is mutably borrowed by the guard here, so the "is it set?"
            // assertion lives in `refused_entry_leaves_the_outer_dispatch_intact`
            // below, which observes the same state the real nested call sees
            // (it reaches the context through a raw pointer, not a borrow).
        }
        assert!(!flag, "dropping the guard must clear the flag");
    }

    /// A nested attempt against an already-dispatching flag is refused, and
    /// the refusal does NOT clear the flag — the outer spin is still running.
    #[test]
    fn refused_entry_leaves_the_outer_dispatch_intact() {
        let mut flag = true; // simulates "outer spin_once is dispatching"
        assert!(
            DispatchGuard::enter(&mut flag).is_none(),
            "must refuse to re-enter while a spin is in progress"
        );
        assert!(
            flag,
            "a refused entry must not clear the outer dispatch flag — \
             the outer spin is still live"
        );
    }

    /// The flag is not sticky: sequential (non-nested) spins each succeed.
    /// A guard that leaked its flag would deadlock every later blocking call.
    #[test]
    fn sequential_entries_each_succeed() {
        let mut flag = false;
        for i in 0..3 {
            let g = DispatchGuard::enter(&mut flag);
            assert!(g.is_some(), "sequential entry {i} must succeed");
            drop(g);
            assert!(!flag, "flag must be clear after entry {i}");
        }
    }
}

#[cfg(test)]
mod qos_override_tests {
    use super::*;
    use nros_rmw::{QoSDurabilityPolicy, QoSReliabilityPolicy};

    #[test]
    fn apply_qos_overrides_matches_topic_and_role() {
        let ovr = [nros_cpp_qos_override_t {
            topic: c"/chatter".as_ptr(),
            role: NROS_CPP_QOS_OVERRIDE_ROLE_PUBLISHER,
            policy: 0, // reliability
            value: 0,  // best_effort
        }];
        let base = nros_rmw::QoSProfile::default(); // Reliable

        let got = unsafe {
            apply_qos_overrides(
                base,
                ovr.as_ptr(),
                ovr.len(),
                "/chatter",
                NROS_CPP_QOS_OVERRIDE_ROLE_PUBLISHER,
            )
        };
        assert_eq!(got.reliability, QoSReliabilityPolicy::BestEffort);

        // Wrong role / topic / empty → untouched.
        let got = unsafe {
            apply_qos_overrides(
                base,
                ovr.as_ptr(),
                ovr.len(),
                "/chatter",
                NROS_CPP_QOS_OVERRIDE_ROLE_SUBSCRIPTION,
            )
        };
        assert_eq!(got.reliability, QoSReliabilityPolicy::Reliable);
        let got = unsafe {
            apply_qos_overrides(
                base,
                ovr.as_ptr(),
                ovr.len(),
                "/other",
                NROS_CPP_QOS_OVERRIDE_ROLE_PUBLISHER,
            )
        };
        assert_eq!(got.reliability, QoSReliabilityPolicy::Reliable);
        let got = unsafe {
            apply_qos_overrides(
                base,
                core::ptr::null(),
                0,
                "/chatter",
                NROS_CPP_QOS_OVERRIDE_ROLE_PUBLISHER,
            )
        };
        assert_eq!(got.reliability, QoSReliabilityPolicy::Reliable);
    }

    #[test]
    fn apply_qos_overrides_durability_and_depth() {
        let ovr = [
            nros_cpp_qos_override_t {
                topic: c"/t".as_ptr(),
                role: NROS_CPP_QOS_OVERRIDE_ROLE_SUBSCRIPTION,
                policy: 1,
                value: 1,
            },
            nros_cpp_qos_override_t {
                topic: c"/t".as_ptr(),
                role: NROS_CPP_QOS_OVERRIDE_ROLE_SUBSCRIPTION,
                policy: 3,
                value: 42,
            },
        ];
        let got = unsafe {
            apply_qos_overrides(
                nros_rmw::QoSProfile::default(),
                ovr.as_ptr(),
                ovr.len(),
                "/t",
                NROS_CPP_QOS_OVERRIDE_ROLE_SUBSCRIPTION,
            )
        };
        assert_eq!(got.durability, QoSDurabilityPolicy::TransientLocal);
        assert_eq!(got.depth, 42);
    }

    /// Issue 0312-adjacent — `NodeId` is an INDEX, so the first node a C/C++
    /// entry creates is `NodeId(0)`. The handle field stores it BIASED BY ONE
    /// so that value stays distinguishable from "no node registered"; before
    /// the bias, eight `node_id != 0` checks read a single-node entry's only
    /// node as absent.
    /// Issue 0312 — an empty type hash becomes the documented "unknown"
    /// spelling, because the raw empty string produces a liveliness keyexpr
    /// ROS 2 discovery silently ignores.
    #[test]
    fn an_empty_type_hash_normalizes_to_the_unspecified_sentinel() {
        assert_eq!(normalize_type_hash(""), TYPE_HASH_UNSPECIFIED);
        // A real hash is passed through untouched.
        assert_eq!(normalize_type_hash("RIHS01_abc"), "RIHS01_abc");
        assert_eq!(
            normalize_type_hash(TYPE_HASH_UNSPECIFIED),
            TYPE_HASH_UNSPECIFIED
        );
    }

    #[test]
    fn node_id_zero_survives_the_handle_round_trip() {
        // Zero-initialised handle = no node registered.
        assert_eq!(decode_node_id(0), None);
        // The FIRST node is index 0 — the case that used to vanish.
        assert_ne!(
            encode_node_id(0),
            0,
            "stored form must not collide with the sentinel"
        );
        assert_eq!(decode_node_id(encode_node_id(0)), Some(0));
        // Later nodes round-trip unchanged.
        for raw in [1u8, 3, 7, 254] {
            assert_eq!(decode_node_id(encode_node_id(raw)), Some(raw), "raw={raw}");
        }
    }
}

/// phase-463 W2 -- the census a RUN produces is the census the recorder saw.
///
/// The same fixture sequence `metadata_hooks::census_fixture_tests` drives
/// through the real ABI (one subscription at `QoS(1)`, one publisher at the
/// default profile, one wall timer, one guard condition, two parameters), but
/// reached the way a generated native entry reaches it: as the `setup`
/// function the hosted funnel calls. Nothing here selects a backend or dumps a
/// file; `$NROS_CENSUS_OUT` is the whole input, which is the claim under test.
///
/// W1's test asserts the recorder records; this one asserts that a RUN of the
/// boot funnel puts exactly that document on disk and exits 0 without spinning.
/// The two assert the same facts on purpose: if they ever disagree, the census
/// a host check reads is not what the ABI saw.
///
/// Single-threaded by necessity (`cargo test -p nros-cpp --lib
/// --no-default-features --features alloc,env,log,rmw-cffi,metadata-mode,param-services
/// -- census --test-threads=1`): the switch is a process environment variable
/// and the recorder is a process global, which is what census mode IS.
// `check-std-census` reads a test gate off a SINGLE attribute line, and rustfmt
// wraps the five-conjunct gate below over several; the bare `#[cfg(test)]`
// first is that line (cfg attributes AND together, so it narrows nothing).
#[cfg(test)]
#[cfg(all(
    test,
    feature = "env",
    feature = "rmw-cffi",
    feature = "metadata-mode",
    feature = "param-services"
))]
mod census_funnel_tests {
    use std::{env, fs};

    use core::{ffi::c_void, mem::MaybeUninit};

    use crate::{
        NROS_CPP_RET_OK,
        guard_condition::nros_cpp_guard_condition_create,
        nros_cpp_node_create_ex, nros_cpp_node_options_t, nros_cpp_node_t, nros_cpp_qos_t,
        params_shim::{nros_cpp_node_declare_param_bool, nros_cpp_node_declare_param_double},
        publisher::nros_cpp_publisher_create,
        subscription::nros_cpp_subscription_create,
        timer::nros_cpp_timer_create,
    };

    unsafe extern "C" fn noop(_context: *mut c_void) {}

    fn qos_depth(depth: i32) -> nros_cpp_qos_t {
        nros_cpp_qos_t {
            reliability: crate::nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABLE,
            durability: crate::nros_cpp_qos_durability_t::NROS_CPP_QOS_VOLATILE,
            history: crate::nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_LAST,
            liveliness_kind: crate::nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_NONE,
            depth,
            deadline_ms: 0,
            lifespan_ms: 0,
            liveliness_lease_ms: 0,
            avoid_ros_namespace_conventions: 0,
            tx_express: 0,
        }
    }

    /// What a generated entry's `__nros_entry_setup` does, in miniature: create
    /// the node, then declare its entities and parameters.
    unsafe extern "C" fn fixture_setup(exec: *mut c_void) -> i32 {
        let opts = nros_cpp_node_options_t::default();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"census_fixture".as_ptr(), &opts, node.as_mut_ptr())
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        let node = node.as_mut_ptr().cast_const();

        let mut sub = MaybeUninit::<nros::internals::RmwSubscriber>::uninit();
        let rc = unsafe {
            nros_cpp_subscription_create(
                node,
                c"/control/command/control_cmd".as_ptr(),
                c"autoware_control_msgs::msg::dds_::Control_".as_ptr(),
                c"".as_ptr(),
                qos_depth(1),
                sub.as_mut_ptr().cast::<c_void>(),
            )
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }

        // `nros_cpp_publisher_create` writes a `CppPublisher` (the handle plus
        // its monitor-cell pointer), so the storage is that type, never the
        // bare handle, which is one pointer short.
        let mut publisher = MaybeUninit::<crate::publisher::CppPublisher>::uninit();
        let rc = unsafe {
            nros_cpp_publisher_create(
                node,
                c"/system/emergency/control_cmd".as_ptr(),
                c"autoware_control_msgs::msg::dds_::Control_".as_ptr(),
                c"".as_ptr(),
                qos_depth(10),
                publisher.as_mut_ptr().cast::<c_void>(),
            )
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }

        let mut handle_id = 0usize;
        let rc = unsafe {
            nros_cpp_timer_create(exec, 33, Some(noop), core::ptr::null_mut(), &mut handle_id)
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }

        let mut guard = MaybeUninit::<nros_node::GuardCondition>::uninit();
        let rc = unsafe {
            nros_cpp_guard_condition_create(
                exec,
                Some(noop),
                core::ptr::null_mut(),
                guard.as_mut_ptr().cast::<c_void>(),
                core::ptr::null_mut(),
            )
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }

        let rc = unsafe { nros_cpp_node_declare_param_double(node, c"rate".as_ptr(), 30.0) };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        let rc =
            unsafe { nros_cpp_node_declare_param_bool(node, c"use_pull_over".as_ptr(), false) };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        0
    }

    fn array_between<'a>(json: &'a str, key: &str) -> &'a str {
        let start = json
            .find(key)
            .unwrap_or_else(|| panic!("{key} missing in {json}"));
        let rows = &json[start..];
        &rows[..rows.find(']').expect("array end")]
    }

    /// GitHub #6518 -- how many nodes the many-node fixture creates: two past
    /// the build's node count, so every table a census reaches by node slot is
    /// exercised past the size the build alone would give it.
    const MANY_NODES: usize = nros_node::config::MAX_NODES + 2;

    /// A setup that creates [`MANY_NODES`] nodes, each with one publisher.
    unsafe extern "C" fn many_nodes_setup(_exec: *mut c_void) -> i32 {
        for i in 0..MANY_NODES {
            let name = std::ffi::CString::new(std::format!("many_{i}")).unwrap();
            let topic = std::ffi::CString::new(std::format!("/many_{i}")).unwrap();
            let opts = nros_cpp_node_options_t::default();
            // Leaked: the census reads every node and entity after setup, so
            // their storage outlives this function, as a real entry's does.
            let node = std::boxed::Box::leak(std::boxed::Box::new(
                MaybeUninit::<nros_cpp_node_t>::uninit(),
            ));
            let rc =
                unsafe { nros_cpp_node_create_ex(_exec, name.as_ptr(), &opts, node.as_mut_ptr()) };
            if rc != NROS_CPP_RET_OK {
                return rc as i32;
            }
            let publisher = std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::<
                crate::publisher::CppPublisher,
            >::uninit()));
            let rc = unsafe {
                nros_cpp_publisher_create(
                    node.as_ptr(),
                    topic.as_ptr(),
                    c"std_msgs::msg::dds_::String_".as_ptr(),
                    c"".as_ptr(),
                    qos_depth(1),
                    publisher.as_mut_ptr().cast::<c_void>(),
                )
            };
            if rc != NROS_CPP_RET_OK {
                return rc as i32;
            }
        }
        NROS_CPP_RET_OK
    }

    /// GitHub #6518 -- a census records every node the code creates, past the
    /// build's node count. The census executor binds up to its own ceiling, so
    /// a table it reaches that the build sized by its node count alone refused
    /// the node after the last slot, and the census stopped there. This is the
    /// end-to-end half of the const assertions in `nros::census_hooks`: it
    /// fails for ANY such table on the path, named there or not.
    #[test]
    fn a_census_records_every_node_past_the_builds_node_count() {
        nros::metadata_mode::reset();
        let out = env::temp_dir().join("nros-census-many-nodes.json");
        let _ = fs::remove_file(&out);
        // SAFETY: single-threaded, as `census_out_makes_the_funnel_dump_and_exit`.
        unsafe {
            env::set_var("NROS_CENSUS_OUT", &out);
            env::remove_var("NROS_RMW");
            env::remove_var("NROS_ENTRY_SPIN_MS");
        }
        let rc = unsafe {
            crate::nros_board_native_run_components_named(
                c"many_nodes".as_ptr(),
                Some(many_nodes_setup),
            )
        };
        unsafe { env::remove_var("NROS_CENSUS_OUT") };
        let json = fs::read_to_string(&out).expect("the census file");
        let _ = fs::remove_file(&out);
        assert_eq!(rc, 0, "every node fits a census executor: {json}");
        for i in 0..MANY_NODES {
            assert!(
                json.contains(&std::format!("\"/many_{i}\"")),
                "node {i} of {MANY_NODES} and its publisher are recorded: {json}"
            );
        }
    }

    #[test]
    fn census_out_makes_the_funnel_dump_and_exit() {
        nros::metadata_mode::reset();
        let out = env::temp_dir().join("nros-census-funnel.json");
        let _ = fs::remove_file(&out);

        // SAFETY (both blocks): the crate's tests run single-threaded under the
        // `census-entry-produces-census` recipe, which is also the shape census
        // mode itself requires.
        unsafe {
            env::set_var("NROS_CENSUS_OUT", &out);
            // NOT set: the funnel selects the recording backend itself, and
            // that is half of what this test is for.
            env::remove_var("NROS_RMW");
            env::remove_var("NROS_ENTRY_SPIN_MS");
        }
        let rc = unsafe {
            crate::nros_board_native_run_components_named(
                c"census_fixture".as_ptr(),
                Some(fixture_setup),
            )
        };
        unsafe { env::remove_var("NROS_CENSUS_OUT") };
        assert_eq!(rc, 0, "a census run exits 0 where a boot would spin");

        let json = fs::read_to_string(&out).expect("the census file");
        let _ = fs::remove_file(&out);

        // issue 1532 — assert against the CONSTANT, never a literal. This read
        // `"version":2` while the emitter had been on 3 since phase-457 W3
        // (`7376f12f7`), so the test was a second producer of a number only the
        // emitter gets to decide, and it drifted the moment the emitter moved.
        let want = alloc::format!(
            "\"version\":{}",
            nros::node_metadata::SOURCE_METADATA_SCHEMA_VERSION
        );
        assert!(json.contains(&want), "schema {want}: {json}");

        let subs = array_between(&json, "\"subscribers\":");
        assert_eq!(
            subs.matches("\"id\":").count(),
            1,
            "one subscription: {subs}"
        );
        assert!(subs.contains("/control/command/control_cmd"), "{subs}");
        assert!(
            subs.contains("\"depth\":1,"),
            "the QoS the code passed, not a default: {subs}"
        );

        let pubs = array_between(&json, "\"publishers\":");
        // With `rosout` the census also records the node's `/rosout` writer,
        // which the runtime creates and which says so; nothing else does.
        let runtime = pubs.matches("\"creator\":\"runtime\"").count();
        assert_eq!(
            runtime,
            usize::from(cfg!(feature = "rosout")),
            "the runtime's /rosout writer: {pubs}"
        );
        assert_eq!(
            pubs.matches("\"id\":").count() - runtime,
            1,
            "one application publisher: {pubs}"
        );
        assert!(
            pubs.contains("\"depth\":10,"),
            "the default profile: {pubs}"
        );

        let timers = array_between(&json, "\"timers\":");
        assert!(
            timers.contains("\"kind\":\"wall\",\"period_ms\":33,"),
            "one wall timer at the code's period: {timers}"
        );
        assert!(
            timers.contains("\"kind\":\"guard_condition\""),
            "one guard condition, under its own kind: {timers}"
        );
        assert_eq!(
            timers.matches("\"kind\":").count(),
            2,
            "two slot rows: {timers}"
        );

        let params = array_between(&json, "\"parameters\":");
        assert!(
            params.contains("\"name\":\"rate\",\"type\":\"double\",\"default\":30.0,"),
            "the declared type and code default: {params}"
        );
        assert!(
            params.contains("\"name\":\"use_pull_over\",\"type\":\"bool\",\"default\":false,"),
            "{params}"
        );
        assert_eq!(
            params.matches("\"name\":").count(),
            2,
            "two parameters: {params}"
        );

        nros::metadata_mode::reset();
    }

    /// More callback slots than this build's executor holds: the build's
    /// `MAX_CBS` plus three, all wall timers (each claims one slot, and a timer
    /// is the one entity whose slot is the whole of its cost).
    fn over_sized_timer_count() -> usize {
        nros_node::ExecutorSizing::DEFAULT.cbs + 3
    }

    /// A component whose code creates more callbacks than the build was sized
    /// for -- what a contract one entity short produces, since the native
    /// image's `MAX_CBS` is derived from the contract.
    unsafe extern "C" fn over_sized_setup(exec: *mut c_void) -> i32 {
        let opts = nros_cpp_node_options_t::default();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"census_oversized".as_ptr(), &opts, node.as_mut_ptr())
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        for i in 0..over_sized_timer_count() {
            let mut handle_id = 0usize;
            let rc = unsafe {
                nros_cpp_timer_create(
                    exec,
                    100 + i as u64,
                    Some(noop),
                    core::ptr::null_mut(),
                    &mut handle_id,
                )
            };
            if rc != NROS_CPP_RET_OK {
                return rc as i32;
            }
        }
        0
    }

    /// Issue 1419 -- the census executor is sized for the CODE, not for the
    /// contract it checks.
    ///
    /// Before: the census run opened its executor at the build's `MAX_CBS`, so
    /// the slot the contract forgot stopped setup at `ExecutorFull`, the census
    /// came out INCOMPLETE, and the entity that did not fit was the one row the
    /// recorder never saw. Measured on `examples/workspaces/cpp`'s
    /// `linux_entry` built with `NROS_EXECUTOR_MAX_CBS=1`: exit 250,
    /// `0 sub / 1 pub / 1 timer`, `census INCOMPLETE`. After: every timer is
    /// recorded and the run exits 0.
    ///
    /// The second half is the negative control, and the reason the resize is
    /// keyed on the census switch rather than on `metadata-mode`: the SAME
    /// setup on the same funnel with no `$NROS_CENSUS_OUT` -- a normal boot of
    /// the census-capable image -- still stops at the build's `MAX_CBS`. The
    /// shipped image's sizing is unchanged; only the instrument stopped being
    /// measured with the ruler it checks.
    #[test]
    fn census_is_not_sized_by_the_contract_it_checks() {
        nros::metadata_mode::reset();
        let out = env::temp_dir().join("nros-census-oversized.json");
        let _ = fs::remove_file(&out);
        // SAFETY: single-threaded by this module's contract (see above).
        unsafe {
            env::set_var("NROS_CENSUS_OUT", &out);
            env::remove_var("NROS_RMW");
            env::remove_var("NROS_ENTRY_SPIN_MS");
        }
        let rc = unsafe {
            crate::nros_board_native_run_components_named(
                c"census_oversized".as_ptr(),
                Some(over_sized_setup),
            )
        };
        unsafe { env::remove_var("NROS_CENSUS_OUT") };
        assert_eq!(
            rc,
            0,
            "a census of code with {} callbacks against a build sized for {} must \
             record every one, not stop at ExecutorFull",
            over_sized_timer_count(),
            nros_node::ExecutorSizing::DEFAULT.cbs
        );
        let json = fs::read_to_string(&out).expect("the census file");
        let _ = fs::remove_file(&out);
        let timers = array_between(&json, "\"timers\":");
        assert_eq!(
            timers.matches("\"kind\":\"wall\"").count(),
            over_sized_timer_count(),
            "every timer the code created: {timers}"
        );
        nros::metadata_mode::reset();

        // Negative control: a NORMAL boot of the same image, same setup. The
        // recording backend is selected by hand only so that no router is
        // needed; what is under test is the executor's sizing.
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();
        // SAFETY: as above.
        unsafe {
            env::set_var("NROS_RMW", nros::census_hooks::RECORDER_RMW);
            env::set_var("NROS_ENTRY_SPIN_MS", "1");
        }
        let rc = unsafe {
            crate::nros_board_native_run_components_named(
                c"census_oversized".as_ptr(),
                Some(over_sized_setup),
            )
        };
        unsafe {
            env::remove_var("NROS_RMW");
            env::remove_var("NROS_ENTRY_SPIN_MS");
        }
        assert_ne!(
            rc, 0,
            "a normal boot must keep the build's MAX_CBS -- the census resize leaked \
             out of census mode"
        );
        nros::metadata_mode::reset();
    }

    /// Issue 1419 -- an image that links the recorder reserves the recorder's
    /// registry slot BESIDE the backends it declares, never out of them.
    ///
    /// Measured on `examples/workspaces/derived-sched-tasks-cpp`: a single-entry
    /// native configure names its sizing descriptor to cargo, the descriptor
    /// says `backend_count = 1`, and the registry held exactly that one slot --
    /// zenoh's. The census's recorder registration then failed silently and the
    /// run died at backend selection (`$NROS_RMW names a backend that is not
    /// registered`, exit 253), so the island-shaped workspace could not produce
    /// a census at all. This build of `nros-cpp` links the recorder
    /// (`metadata-mode`), so its registry must say so.
    #[test]
    fn the_recorder_has_a_registry_slot_of_its_own() {
        // A constant: checked at compile time, so the build itself refuses it.
        const {
            assert!(
                nros_rmw_metadata::RECORDER_SLOT,
                "metadata-mode links nros-rmw-metadata, which must reserve its own slot"
            )
        };
        assert_eq!(
            nros_rmw_metadata::REGISTRY_SLOTS,
            nros_rmw_metadata::DECLARED_BACKENDS + 1,
            "the recorder's slot is added to the declared backends, not carved out of them"
        );
    }

    /// Caller storage for one contract-monitor row, 8-aligned and static, as a
    /// generated entry's `__nros_mon_storage` is.
    #[repr(C, align(8))]
    struct RowStorage([u8; crate::NROS_CPP_MONITOR_ROW_STORAGE]);
    static mut CONTRACTED_ROW_STORAGE: RowStorage =
        RowStorage([0; crate::NROS_CPP_MONITOR_ROW_STORAGE]);

    /// The contracted topic: the fixture's publisher, and the monitor row's.
    const CONTRACTED_TOPIC: &core::ffi::CStr = c"/system/emergency/control_cmd";

    /// What a CONTRACTED generated entry's setup does (`monitor_install.jinja`):
    /// install the monitor table BEFORE any node exists — a publisher attaches
    /// its counter cell at create time — and return its rc if refused; then
    /// create the node and its contracted publisher.
    unsafe extern "C" fn contracted_setup(exec: *mut c_void) -> i32 {
        let rows = [crate::nros_cpp_monitor_row_t {
            topic: CONTRACTED_TOPIC.as_ptr(),
            fqn: c"/census_contracted/control_cmd".as_ptr(),
            min_rate_hz_milli: 10_000,
            max_latency_ms: 0,
            route_trigger: core::ptr::null(),
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            min_rate_tolerance_stated: 0,
            min_rate_tolerance_us: 0,
        }];
        let tables = crate::nros_cpp_monitor_tables_t {
            rows: rows.as_ptr(),
            n_rows: rows.len(),
            row_storage: core::ptr::addr_of_mut!(CONTRACTED_ROW_STORAGE).cast::<c_void>(),
            row_storage_len: crate::NROS_CPP_MONITOR_ROW_STORAGE,
            ages: core::ptr::null(),
            n_ages: 0,
            age_storage: core::ptr::null_mut(),
            age_storage_len: 0,
        };
        let rc = unsafe { crate::nros_cpp_install_monitors(exec, &tables) };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        let opts = nros_cpp_node_options_t::default();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(
                exec,
                c"census_contracted".as_ptr(),
                &opts,
                node.as_mut_ptr(),
            )
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        // `nros_cpp_publisher_create` writes a `CppPublisher` (the handle plus
        // its monitor-cell pointer), so the storage is that type, never the
        // bare handle, which is one pointer short.
        let mut publisher = MaybeUninit::<crate::publisher::CppPublisher>::uninit();
        let rc = unsafe {
            nros_cpp_publisher_create(
                node.as_mut_ptr().cast_const(),
                CONTRACTED_TOPIC.as_ptr(),
                c"autoware_control_msgs::msg::dds_::Control_".as_ptr(),
                c"".as_ptr(),
                qos_depth(10),
                publisher.as_mut_ptr().cast::<c_void>(),
            )
        };
        if rc != NROS_CPP_RET_OK {
            return rc as i32;
        }
        0
    }

    /// Issue 1693 — the census of a CONTRACTED entry records what its code
    /// creates.
    ///
    /// Before: `nros_cpp_install_monitors` armed the `/diagnostics` reporter in
    /// census mode too. It runs before the first node, the recorder had no
    /// node to attribute the publisher to and refused it, and the install
    /// returned that refusal — so the setup stopped before creating a single
    /// node, the dump found nothing (`rc=-2`) and the run exited 156. Measured
    /// on `examples/workspaces/derived-sched-tasks-cpp`'s `linux_entry`, the
    /// live-peer lane's census prepass. After: the census run arms no reporter
    /// (it never spins, so it could never publish one), records exactly the
    /// node's own publisher — no `/diagnostics` row, which the inventory counts
    /// on its own (`contract_reporters`) — and exits 0.
    #[test]
    fn a_contracted_entry_census_records_its_entities() {
        nros::metadata_mode::reset();
        let out = env::temp_dir().join("nros-census-contracted.json");
        let _ = fs::remove_file(&out);
        // SAFETY: single-threaded by this module's contract (see above).
        unsafe {
            env::set_var("NROS_CENSUS_OUT", &out);
            env::remove_var("NROS_RMW");
            env::remove_var("NROS_ENTRY_SPIN_MS");
        }
        let rc = unsafe {
            crate::nros_board_native_run_components_named(
                c"census_contracted".as_ptr(),
                Some(contracted_setup),
            )
        };
        unsafe {
            env::remove_var("NROS_CENSUS_OUT");
            env::remove_var("NROS_RMW");
        }
        assert_eq!(
            rc, 0,
            "a contracted entry's census run must exit 0 -- the monitor install \
             stopped its setup before any node existed"
        );
        let json = fs::read_to_string(&out).expect("the census file");
        let _ = fs::remove_file(&out);
        let pubs = array_between(&json, "\"publishers\":");
        // Not counted: the node's `/rosout` writer (with `rosout`), which is
        // the runtime's and says so.
        let runtime = pubs.matches("\"creator\":\"runtime\"").count();
        assert_eq!(
            pubs.matches("\"id\":").count() - runtime,
            1,
            "exactly the node's own publisher: {pubs}"
        );
        assert!(pubs.contains("/system/emergency/control_cmd"), "{pubs}");
        assert!(
            !json.contains(nros::contract::DIAG_TOPIC),
            "a census run arms no /diagnostics reporter: {json}"
        );
        nros::metadata_mode::reset();
    }

    /// The predicate's negative control: only the recorder's selector makes a
    /// census run. Unset, empty and a shipping backend's name are all boots.
    #[test]
    fn only_the_recorder_selector_is_a_census_run() {
        // GitHub #7825 -- an earlier test in this process armed the recorder,
        // which marks the process a recording run; start from a boot.
        nros_node::executor::registration_observer::clear_recording_run_for_test();
        // SAFETY: as above.
        unsafe { env::remove_var("NROS_RMW") };
        assert!(!nros::census_hooks::recording_run(), "unset");
        unsafe { env::set_var("NROS_RMW", "zenoh") };
        assert!(!nros::census_hooks::recording_run(), "a shipping backend");
        unsafe { env::set_var("NROS_RMW", "") };
        assert!(!nros::census_hooks::recording_run(), "empty is unset");
        unsafe { env::set_var("NROS_RMW", nros::census_hooks::RECORDER_RMW) };
        assert!(nros::census_hooks::recording_run(), "the recorder");
        unsafe { env::remove_var("NROS_RMW") };
    }

    /// No switch, no mode: the funnel that was not asked for a census must not
    /// write one, and must not take the recording backend either.
    #[test]
    fn no_census_out_leaves_the_funnel_alone() {
        // SAFETY: as above.
        unsafe { env::remove_var("NROS_CENSUS_OUT") };
        assert!(crate::census_out_path().is_none());
        // SAFETY: as above.
        unsafe { env::set_var("NROS_CENSUS_OUT", "") };
        assert!(
            crate::census_out_path().is_none(),
            "an empty value is unset, not a file called \"\""
        );
        // SAFETY: as above.
        unsafe { env::remove_var("NROS_CENSUS_OUT") };
    }
}

// ---------------------------------------------------------------------------
// phase-361 W8.e / issue 0594 — capabilities REQUIRE the heap / the standard
// library, they do not enable it. Turning `alloc` or `std` on for the user
// silently changes what their firmware image is; naming the feature they must
// add does not.
// ---------------------------------------------------------------------------
#[cfg(all(feature = "bridge", not(feature = "alloc")))]
compile_error!("`bridge` boxes every entity handle: add \"alloc\" to this crate's features");

// phase-359 W10 follow-up — these two were FREE-RIDING on `nros`'s guards, and
// one of them stopped being covered the moment `nros`'s was corrected.
//
// `nros/metadata-mode` used to require `std`, which covered this crate's file
// write by accident. It requires `alloc` now (its own code needed only a heap
// and a lock — the file write is HERE), so a `metadata-mode` build without
// `std` reached `std::fs::write` and produced a raw "cannot find crate `std`"
// four frames from anything a user could act on. Relaxing a guard in one crate
// exposed a missing guard in another that had never named its own requirement.
//
// The sweep is bounded by `check-std-census`, not by the feature list: a
// capability can only require a flavour if its gated code names it, and the
// census enumerates every non-test `std::` site in the tree. Of the 25, these
// two are the only ones gated by a CAPABILITY of this crate rather than by
// `std` itself.
//
// phase-359 W10 stage C — `std` is gone. The file write and the environment go
// through the C library (`nros::env`), so `metadata-mode` requires a hosted
// Linux target, and `env` needs no guard of its own here: `nros/env` refuses a
// non-Linux target itself.
#[cfg(all(feature = "metadata-mode", not(target_os = "linux")))]
compile_error!(
    "`metadata-mode` writes the sidecar file (`nros_cpp_metadata_dump`) through the C library: \
     it exists only on a hosted Linux target"
);

/// Resolve boot config, with the environment rung when this build has the
/// `env` capability.
///
/// issue 0687 — `ExecutorConfig::try_resolve` used to take ~~`hosted_env: bool`~~
/// and read the process environment inside the core crate. The core takes
/// values now, so the cfg that decides whether there IS an environment lives at
/// the edge that has one.
fn resolve_boot(
    baked: nros_node::BootConfig<'_>,
) -> Result<nros_node::ExecutorConfig<'_>, nros_node::BootConfigError> {
    // Issue 1763 / phase-359 W10 stage B — every image inside a host process
    // has an environment, `std` or not (threadx-linux, freertos-posix), and
    // the one reader takes it through the C library's `getenv`. So does a
    // NuttX task (RFC-0140 Decision 9).
    #[cfg(any(target_os = "linux", target_os = "nuttx"))]
    {
        nros::env::try_resolve_hosted(baked)
    }
    #[cfg(not(any(target_os = "linux", target_os = "nuttx")))]
    {
        nros_node::ExecutorConfig::try_resolve(baked)
    }
}

/// `$NROS_ENTRY_SPIN_MS` — the bounded-spin budget for a native entry, `0` for
/// "run until the process is signalled".
///
/// issue 0687 — one reader. The two native entries each parsed this variable
/// themselves, at different widths (`u32` and `u64`), which is how the same
/// name comes to mean two things: the `u32` site silently fell back to
/// "unbounded" for any value above 4.29e9 ms while the `u64` site accepted it.
/// Both take the same answer now, and the entry that wants 32 bits saturates
/// rather than wrapping to a value nobody asked for.
///
/// phase-581 W15 — through `nros_env::entry_spin_ms`, the reader every road
/// shares (`forever` is unbounded here, as any non-number was).
#[cfg(feature = "env")]
fn entry_spin_ms() -> u64 {
    nros_env::entry_spin_ms().unwrap_or(0)
}

// ── Serialization format (RFC-0088 D5) ──────────────────────────────────
//
// The discriminant of the format the linked backend speaks, lowered by
// `cbindgen` into `nros_cpp_ffi.h` as
// `#define NROS_CPP_SERIALIZATION_FORMAT_ID`. `rclcpp/detail/serialization_format.hpp`
// lifts it into `rclcpp::SerializationFormat` and asserts every typed entity's
// message type against it.
//
// It is emitted HERE, into the C++ crate's own FFI header, rather than reused
// from `nros-c`'s `NROS_SERIALIZATION_FORMAT_ID`, so that no C++ header has to
// include a C API header to get it. Reaching `rclc/detail/nros_generated.h` from a
// generated message header would put it BEFORE `nros_cpp_ffi.h` in include
// order, and that order is one-way (issue 0160: the FFI struct mirrors).
//
// The literal is a MIRROR — `cbindgen` runs with `parse_deps = false` and
// evaluates no expressions — and the `const _` below is what makes it true:
// it compares against `nros_node::session::IMAGE_SERIALIZATION_FORMAT_ID`, the
// same constant `nros_node::format_check` asserts on. A backend whose format is
// not CDR fails this crate's build naming the drift, instead of shipping a
// header that quietly disagrees with the backend the image links.
//
// **Only meaningful in a single-backend image** (RFC-0088 D5). A bridge image
// links two backends and has no single answer; it asks per session, with
// `rclcpp::Node::serialization_format()`. `scripts/check-format-macro-scope.py`
// refuses a bridge-linked translation unit that references the macro.

/// Image-local discriminant of the linked backend's serialization format
/// (`nros_serdes::format::SerializationFormatId`). Image-local:
/// never persist it, never compare it across images.
pub const NROS_CPP_SERIALIZATION_FORMAT_ID: u8 = 1;

/// Cross-image identity of the linked backend's serialization format.
/// Not lowered to C++ (cbindgen maps no Rust `&str` to a C constant);
/// `nros::linked_format_name()` derives the name from the discriminant.
pub const NROS_CPP_SERIALIZATION_FORMAT: &str = "cdr";

// GATED on `rmw-cffi`, for the same reason and by the same rule as the sibling
// block in `nros-c/src/constants.rs` — this is the SECOND site of that defect,
// and the first fix landed only on the one the error message named.
// `nros_node::session` is `#[cfg(any(has_rmw, test))]`, `has_rmw` is exactly
// nros-node's `rmw-cffi` feature, and nros-cpp's own `rmw-cffi` forwards to it
// (`nros/rmw-cffi` + `nros-c/rmw-cffi`). Ungated, the block named a module that
// exists in no RMW-less combo, so the crate failed to COMPILE there.
#[cfg(feature = "rmw-cffi")]
const _: () = {
    // RFC-0088
    assert!(
        NROS_CPP_SERIALIZATION_FORMAT_ID
            == nros_node::session::IMAGE_SERIALIZATION_FORMAT_ID.as_u8(),
        "NROS_CPP_SERIALIZATION_FORMAT_ID no longer matches the linked \
         backend — update the mirror (and the C++ headers that assert on it)"
    );
    let mirrored = NROS_CPP_SERIALIZATION_FORMAT.as_bytes();
    let linked = nros_node::session::IMAGE_SERIALIZATION_FORMAT.as_bytes();
    // RFC-0088
    assert!(
        mirrored.len() == linked.len(),
        "NROS_CPP_SERIALIZATION_FORMAT no longer matches the linked backend: update the mirror"
    );
    let mut i = 0;
    while i < mirrored.len() {
        // RFC-0088
        assert!(
            mirrored[i] == linked[i],
            "NROS_CPP_SERIALIZATION_FORMAT no longer matches the linked backend: update the mirror"
        );
        i += 1;
    }
};

// phase-436 A2 — reading the jitter and park probes from a C entry. The encoding
// is tested directly; the null-handle contract is tested at the ABI. A live
// executor's numbers are the Rust accessors', covered in `nros-node`.
#[cfg(all(test, feature = "rmw-cffi"))]
mod jitter_readout_tests {
    use super::*;
    use nros_node::executor::WakeSourceId;

    #[test]
    fn every_wake_source_maps_to_a_distinct_code() {
        assert_eq!(
            wake_source_code(WakeSourceId::CallerBudget),
            (NROS_CPP_WAKE_SOURCE_CALLER_BUDGET, 0)
        );
        assert_eq!(
            wake_source_code(WakeSourceId::Timer),
            (NROS_CPP_WAKE_SOURCE_TIMER, 0)
        );
        assert_eq!(
            wake_source_code(WakeSourceId::Session),
            (NROS_CPP_WAKE_SOURCE_SESSION, 0)
        );
        assert_eq!(
            wake_source_code(WakeSourceId::Platform(5)),
            (NROS_CPP_WAKE_SOURCE_PLATFORM, 5)
        );
        let codes = [
            NROS_CPP_WAKE_SOURCE_CALLER_BUDGET,
            NROS_CPP_WAKE_SOURCE_TIMER,
            NROS_CPP_WAKE_SOURCE_SESSION,
            NROS_CPP_WAKE_SOURCE_PLATFORM,
        ];
        for i in 0..codes.len() {
            for j in (i + 1)..codes.len() {
                assert_ne!(codes[i], codes[j], "two wake sources share a code");
            }
        }
    }

    #[test]
    fn a_null_handle_is_refused_and_writes_nothing() {
        let (mut max, mut late, mut total, mut gran) = (7u64, 7u32, 7u32, 7u64);
        let rc = unsafe {
            nros_cpp_executor_release_jitter(
                core::ptr::null_mut(),
                &mut max,
                &mut late,
                &mut total,
                &mut gran,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(
            (max, late, total, gran),
            (7, 7, 7, 7),
            "a refused call wrote its outputs"
        );

        let (mut bound, mut achieved, mut src, mut idx) = (7u64, 7u64, 7u8, 7u8);
        let rc = unsafe {
            nros_cpp_executor_last_park(
                core::ptr::null_mut(),
                &mut bound,
                &mut achieved,
                &mut src,
                &mut idx,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(
            (bound, achieved, src, idx),
            (7, 7, 7, 7),
            "a refused call wrote its outputs"
        );
    }

    /// phase-436 A3 — a readout that reports per window must be able to reset
    /// the statistics, or one boot-time outlier pins the maximum forever.
    #[test]
    fn clearing_the_jitter_stats_refuses_a_null_handle() {
        let rc = unsafe { nros_cpp_executor_clear_release_jitter_stats(core::ptr::null_mut()) };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
    }

    /// phase-436 A2b / A2c — the two calls added beside the readout keep its
    /// null-handle contract.
    #[test]
    fn the_wait_paced_cadence_and_granule_count_refuse_a_null_handle() {
        let rc = unsafe {
            nros_cpp_executor_set_spin_nominal_wait_paced_us(core::ptr::null_mut(), 1_500)
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        let mut beyond = 7u32;
        let rc = unsafe {
            nros_cpp_executor_late_wakes_beyond_granularity(core::ptr::null_mut(), &mut beyond)
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(beyond, 7, "a refused call wrote its output");
    }
}

/// Issue 1568 — THE refusal every executor-storage path takes. A block sized
/// from a different build's header must be refused, never overrun: 1566's
/// 560-vs-640 is what a short buffer costs.
#[cfg(test)]
mod executor_storage_check_tests {
    use super::*;

    /// A u64 buffer one executor-and-a-word long, so both a short and an
    /// exact request fit inside the allocation the test owns.
    fn backing() -> alloc::vec::Vec<u64> {
        alloc::vec![0u64; nros_cpp_executor_storage_size() / 8 + 1]
    }

    #[test]
    fn the_size_is_the_generated_opaque_units() {
        assert_eq!(
            nros_cpp_executor_storage_size(),
            CPP_EXECUTOR_OPAQUE_U64S * 8
        );
    }

    #[test]
    fn exactly_the_build_size_is_accepted() {
        let b = backing();
        let need = nros_cpp_executor_storage_size();
        assert_eq!(
            nros_cpp_executor_storage_check(b.as_ptr().cast(), need),
            NROS_CPP_RET_OK
        );
        assert_eq!(
            nros_cpp_executor_storage_check(b.as_ptr().cast(), need + 8),
            NROS_CPP_RET_OK
        );
    }

    #[test]
    fn one_word_short_is_refused() {
        let b = backing();
        let need = nros_cpp_executor_storage_size();
        assert_eq!(
            nros_cpp_executor_storage_check(b.as_ptr().cast(), need - 8),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
    }

    #[test]
    fn a_stride_that_is_not_whole_words_is_refused() {
        let b = backing();
        let need = nros_cpp_executor_storage_size();
        assert_eq!(
            nros_cpp_executor_storage_check(b.as_ptr().cast(), need + 4),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
    }

    #[test]
    fn a_misaligned_or_null_block_is_refused() {
        let b = backing();
        let need = nros_cpp_executor_storage_size();
        let odd = (b.as_ptr() as *const u8).wrapping_add(4);
        assert_eq!(
            nros_cpp_executor_storage_check(odd.cast(), need),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            nros_cpp_executor_storage_check(core::ptr::null(), need),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
    }

    /// Issue 1597 — the host runners take the same refusal as the RTOS ones,
    /// BEFORE any session opens: a stride one word short of this build's
    /// executor returns `INVALID_ARGUMENT` and no sched task's `setup` ever runs.
    #[cfg(all(feature = "rmw-cffi", feature = "env"))]
    mod native_runners {
        use super::*;
        use core::sync::atomic::{AtomicBool, Ordering};

        static SETUP_RAN: AtomicBool = AtomicBool::new(false);

        /// The app-level registration hook `nros_cpp_init*` names. These tests
        /// reach the runners, which reach `nros_cpp_init`, so the test binary
        /// must define it; it is never CALLED — the refusal returns first,
        /// which is what the tests assert. `metadata_hooks`' census tests
        /// supply a real one when their features are on (the fixture with
        /// `param-services`, issue 1679's no-store test without `param-store`).
        /// cbindgen:ignore
        // cbindgen reads every `#[no_mangle] extern "C"` in the crate, `cfg(test)`
        // or not, and would write a test-only symbol into `nros_cpp_ffi.h`.
        #[cfg(not(all(
            feature = "metadata-mode",
            any(feature = "param-services", not(feature = "param-store"))
        )))]
        #[unsafe(no_mangle)]
        extern "C" fn nros_app_register_backends() {}

        unsafe extern "C" fn mark_setup(_executor: *mut c_void) -> i32 {
            SETUP_RAN.store(true, Ordering::SeqCst);
            0
        }

        fn spec() -> NativeSchedTaskSpecC {
            NativeSchedTaskSpecC {
                name: c"t".as_ptr(),
                groups: core::ptr::null(),
                n_groups: 0,
                priority: 0,
                stack_bytes: 0,
                spin_period_us: 0,
                setup: Some(mark_setup),
                core_plus1: 0,
                preempt_threshold: -1,
                sched_task_class: core::ptr::null(),
                period_us: 0,
                budget_us: 0,
                deadline_us: 0,
                deadline_policy: core::ptr::null(),
            }
        }

        #[test]
        fn a_short_sched_task_stride_is_refused_before_anything_opens() {
            let need = nros_cpp_executor_storage_size();
            let sched_tasks = [spec(), spec()];
            let mut b = alloc::vec![0u64; 2 * (need / 8)];
            let rc = unsafe {
                nros_board_native_run_sched_tasks_in(
                    core::ptr::null(),
                    0,
                    core::ptr::null(),
                    core::ptr::null(),
                    sched_tasks.as_ptr(),
                    sched_tasks.len(),
                    b.as_mut_ptr().cast(),
                    need - 8,
                )
            };
            assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
            assert!(
                !SETUP_RAN.load(Ordering::SeqCst),
                "a refused runner ran setup"
            );
        }

        #[test]
        fn a_short_component_block_is_refused_before_anything_opens() {
            let need = nros_cpp_executor_storage_size();
            let mut b = alloc::vec![0u64; need / 8];
            let rc = unsafe {
                nros_board_native_run_components_named_in(
                    core::ptr::null(),
                    0,
                    core::ptr::null(),
                    core::ptr::null(),
                    Some(mark_setup),
                    b.as_mut_ptr().cast(),
                    need - 8,
                )
            };
            assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
            assert!(
                !SETUP_RAN.load(Ordering::SeqCst),
                "a refused runner ran setup"
            );
        }
    }
}

/// `nros_cpp_install_argv_remaps`'s ABI edge: the parse and the install are
/// `nros_node::ros_args`'s own tests; these hold what the FFI adds — the
/// validate-only NULL handle, the reason buffer, and refusing a bad argv.
#[cfg(all(test, feature = "rmw-cffi"))]
mod install_argv_remaps_tests {
    use super::*;

    fn call(args: &[&core::ffi::CStr], why: &mut [u8]) -> nros_cpp_ret_t {
        let ptrs: alloc::vec::Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        unsafe {
            nros_cpp_install_argv_remaps(
                core::ptr::null_mut(),
                ptrs.len() as c_int,
                ptrs.as_ptr(),
                why.as_mut_ptr().cast(),
                why.len(),
            )
        }
    }

    fn text(why: &[u8]) -> &str {
        let end = why.iter().position(|&b| b == 0).expect("NUL-terminated");
        core::str::from_utf8(&why[..end]).unwrap()
    }

    #[test]
    fn a_remap_validates_and_writes_no_reason() {
        let mut why = [0xAAu8; 64];
        assert_eq!(
            call(&[c"prog", c"--ros-args", c"-r", c"a:=b"], &mut why),
            NROS_CPP_RET_OK
        );
        assert_eq!(
            why[0], 0xAA,
            "an accepted vector must not touch the reason buffer"
        );
    }

    // Without the parameter store, `-p` has nowhere to go and is refused by
    // name. With it, the override is honoured (phase-482 W5); the counterpart
    // below holds that, so neither build leaves the flag untested (#5327).
    #[cfg(not(all(feature = "param-store", feature = "alloc")))]
    #[test]
    fn a_parameter_override_is_refused_by_name() {
        let mut why = [0u8; 256];
        let rc = call(&[c"prog", c"--ros-args", c"-p", c"x:=1"], &mut why);
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        assert!(
            text(&why).contains("`-p`"),
            "reason names the flag: {}",
            text(&why)
        );
    }

    #[cfg(all(feature = "param-store", feature = "alloc"))]
    #[test]
    fn a_parameter_override_is_honoured_with_the_param_store() {
        let mut why = [0xAAu8; 64];
        let rc = call(&[c"prog", c"--ros-args", c"-p", c"x:=1"], &mut why);
        assert_eq!(rc, NROS_CPP_RET_OK);
        assert_eq!(
            why[0], 0xAA,
            "an accepted vector must not touch the reason buffer"
        );
    }

    #[test]
    fn the_reason_is_truncated_and_still_terminated() {
        let mut why = [0xAAu8; 8];
        let rc = call(
            &[c"prog", c"--ros-args", c"--params-file", c"p.yaml"],
            &mut why,
        );
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(text(&why).len(), 7);
    }

    #[test]
    fn a_negative_argc_or_null_argv_is_an_invalid_argument() {
        let rc = unsafe {
            nros_cpp_install_argv_remaps(
                core::ptr::null_mut(),
                -1,
                core::ptr::null(),
                core::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        let rc = unsafe {
            nros_cpp_install_argv_remaps(
                core::ptr::null_mut(),
                2,
                core::ptr::null(),
                core::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        let rc = unsafe {
            nros_cpp_install_argv_remaps(
                core::ptr::null_mut(),
                0,
                core::ptr::null(),
                core::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(
            rc, NROS_CPP_RET_OK,
            "(0, NULL) is what every RTOS board passes"
        );
    }
}

/// A mode whose numbers equal the base's aliases the base tables instead of
/// copying them: the entry bakes it as `rows` NULL / `n_rows` 0, and the carve
/// hands the base slice itself to that mode, taking no storage for it. A mode
/// with numbers of its own is carved exactly as before.
#[cfg(all(test, feature = "rmw-cffi"))]
mod mode_alias_tests {
    use super::*;
    use nros::monitor::{AgeMonitorSpec, MonitorSpec, PubMonitorCell, SubMonitorCell};

    static CELL: PubMonitorCell = PubMonitorCell::new();
    static AGE_CELL: SubMonitorCell = SubMonitorCell::new();
    const fn spec(max_latency_ms: u32) -> MonitorSpec {
        MonitorSpec {
            topic: "/mode/status",
            fqn: "/mode/handler/status",
            min_rate_hz_milli: 9000,
            min_rate_tolerance_us: None,
            max_latency_ms,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &CELL,
        }
    }
    static BASE: [MonitorSpec; 2] = [spec(5), spec(7)];
    static AGES: [AgeMonitorSpec; 1] = [AgeMonitorSpec {
        topic: "/mode/in",
        fqn: "/mode/handler/in",
        max_latency_ms: 0,
        max_outage_ms: 500,
        discovery_allowance_ms: 0,
        deadline_ms: 0,
        cell: &AGE_CELL,
    }];
    static RELAXED: [nros_cpp_mode_row_t; 2] = [
        nros_cpp_mode_row_t {
            min_rate_hz_milli: 9000,
            max_latency_ms: 50,
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
        },
        nros_cpp_mode_row_t {
            min_rate_hz_milli: 9000,
            max_latency_ms: 70,
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
        },
    ];
    static LONG_AGE: [nros_cpp_mode_age_row_t; 1] = [nros_cpp_mode_age_row_t {
        max_latency_ms: 0,
        max_outage_ms: 900,
    }];

    fn aliased(budget: u32) -> nros_cpp_mode_t {
        nros_cpp_mode_t {
            rows: core::ptr::null(),
            n_rows: 0,
            ages: core::ptr::null(),
            n_ages: 0,
            deadlines: core::ptr::null(),
            n_deadlines: 0,
            switch_budget_ms: budget,
            reaction: c"island.tor".as_ptr(),
        }
    }
    fn relaxed() -> nros_cpp_mode_t {
        nros_cpp_mode_t {
            rows: RELAXED.as_ptr(),
            n_rows: RELAXED.len(),
            ages: LONG_AGE.as_ptr(),
            n_ages: LONG_AGE.len(),
            deadlines: core::ptr::null(),
            n_deadlines: 0,
            switch_budget_ms: 0,
            reaction: core::ptr::null(),
        }
    }
    fn tables(modes: &'static [nros_cpp_mode_t], storage_len: usize) -> nros_cpp_mode_tables_t {
        let words = alloc::vec![0u64; storage_len.div_ceil(8)].leak();
        nros_cpp_mode_tables_t {
            modes: modes.as_ptr(),
            n_modes: modes.len(),
            storage: words.as_mut_ptr().cast(),
            storage_len,
            base_deadlines: core::ptr::null(),
            n_base_deadlines: 0,
            sc_ids: core::ptr::null(),
            n_sc_ids: 0,
        }
    }
    fn leak(m: alloc::vec::Vec<nros_cpp_mode_t>) -> &'static [nros_cpp_mode_t] {
        m.leak()
    }

    /// Five modes with the base's numbers -- the safety island's shape --
    /// fit in their table headers alone and each judges by the base slice.
    #[test]
    fn modes_equal_to_the_base_alias_it_and_take_only_their_headers() {
        let modes = leak((0..5).map(|k| aliased(200 + k)).collect());
        let header = core::mem::size_of::<nros::monitor::ModeTables>();
        let t = tables(modes, 6 * header);
        let all = unsafe { carve_mode_tables(&BASE, &AGES, &t) }.expect("headers suffice");
        assert_eq!(all.len(), 6);
        for (k, m) in all.iter().enumerate().skip(1) {
            assert!(
                core::ptr::eq(m.monitors, &BASE[..]),
                "mode {k} aliases the base rows"
            );
            assert!(
                core::ptr::eq(m.ages, &AGES[..]),
                "mode {k} aliases the base ages"
            );
            assert_eq!(
                m.switch_budget_ms,
                200 + k as u32 - 1,
                "its switch budget is kept"
            );
            assert_eq!(m.reaction, "island.tor", "its reaction is kept");
        }
    }

    /// A mode with numbers of its own is carved as before: the base specs
    /// with its numbers, in the storage, beside an aliased mode that takes
    /// none.
    #[test]
    fn a_mode_with_its_own_numbers_is_carved_as_before() {
        let modes = leak(alloc::vec![aliased(210), relaxed()]);
        let header = core::mem::size_of::<nros::monitor::ModeTables>();
        let own = core::mem::size_of_val(&BASE) + core::mem::size_of_val(&AGES);
        let short = tables(modes, 3 * header + own - 8);
        assert_eq!(
            unsafe { carve_mode_tables(&BASE, &AGES, &short) }.err(),
            Some(NROS_CPP_RET_FULL),
            "the differing mode still needs its rows"
        );
        let t = tables(modes, 3 * header + own);
        let all = unsafe { carve_mode_tables(&BASE, &AGES, &t) }.expect("fits");
        assert!(core::ptr::eq(all[1].monitors, &BASE[..]));
        let m = &all[2];
        assert!(!core::ptr::eq(m.monitors, &BASE[..]));
        assert_eq!(m.monitors.len(), 2);
        assert_eq!(m.monitors[0].max_latency_ms, 50);
        assert_eq!(m.monitors[1].max_latency_ms, 70);
        assert_eq!(
            m.monitors[1].fqn, BASE[1].fqn,
            "every other field is the base's"
        );
        assert!(
            core::ptr::eq(m.monitors[0].cell, &CELL),
            "the cells are shared"
        );
        assert_eq!(m.ages[0].max_outage_ms, 900);
    }

    /// A row count that is neither the base's nor an alias is still refused.
    #[test]
    fn a_short_mode_is_refused() {
        let mut m = relaxed();
        m.n_rows = 1;
        let modes = leak(alloc::vec![m]);
        let t = tables(modes, 4096);
        assert_eq!(
            unsafe { carve_mode_tables(&BASE, &AGES, &t) }.err(),
            Some(NROS_CPP_RET_INVALID_ARGUMENT)
        );
    }
}

/// phase-509 P9 -- the scheduler record: its size, its refusals and its seats.
#[cfg(all(test, feature = "rmw-cffi"))]
mod scheduler_tests {
    use super::*;

    fn backing(n: u8) -> alloc::vec::Vec<u64> {
        alloc::vec![0u64; nros_cpp_scheduler_backing_size(n) / 8]
    }

    /// The size is the head plus one seat per level, 8-rounded, and the C
    /// macro (`NROS_CPP_SCHEDULER_BACKING_SIZE`: `8 + 2 ptr + n (8 ptr + 40)`)
    /// reserves at least that (phase-509 P9b item 4: a seat is a worker
    /// record, not an executor).
    #[test]
    fn the_backing_is_a_head_and_one_seat_per_level() {
        let ptr = core::mem::size_of::<usize>();
        for n in [1u8, 3, 8, 32] {
            let exact = (core::mem::size_of::<SchedulerHead>()
                + usize::from(n) * core::mem::size_of::<LevelSeat>())
            .next_multiple_of(8);
            assert_eq!(nros_cpp_scheduler_backing_size(n), exact, "{n} levels");
            let macro_bytes = (8 + 2 * ptr + usize::from(n) * (8 * ptr + 40)).next_multiple_of(8);
            assert!(exact <= macro_bytes, "{n} levels: {exact} > {macro_bytes}");
        }
        assert_eq!(nros_cpp_scheduler_backing_size(0), 0);
        assert_eq!(nros_cpp_scheduler_backing_size(NROS_CPP_MAX_LEVELS + 1), 0);
    }

    /// A short, misaligned or sessionless backing is refused, and a handle
    /// that is not a scheduler answers nothing.
    #[test]
    fn a_short_backing_or_a_foreign_handle_is_refused() {
        let session = 0x1000 as *mut c_void;
        let mut b = backing(3);
        let p = b.as_mut_ptr().cast::<c_void>();
        let bytes = b.len() * 8;
        assert!(
            unsafe { scheduler_init(p, bytes - 8, 0, 3, 0, session, core::ptr::null_mut()) }
                .is_none()
        );
        assert!(
            unsafe {
                scheduler_init(
                    p,
                    bytes,
                    0,
                    3,
                    0,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                )
            }
            .is_none()
        );
        assert!(
            unsafe { scheduler_init(p, bytes, 0, 0, 0, session, core::ptr::null_mut()) }.is_none()
        );
        let odd = unsafe { p.cast::<u8>().add(4) }.cast::<c_void>();
        assert!(
            unsafe { scheduler_init(odd, bytes, 0, 1, 0, session, core::ptr::null_mut()) }
                .is_none()
        );
        // Never opened: the tag is not there.
        assert_eq!(unsafe { nros_cpp_scheduler_level_count(p) }, 0);
        assert!(unsafe { nros_cpp_scheduler_level_executor(p, 0) }.is_null());
        assert_eq!(
            unsafe { nros_cpp_scheduler_level_count(core::ptr::null_mut()) },
            0
        );
    }

    /// Each level is seated once, its stack is answered per level, and a
    /// level past the count is refused.
    #[test]
    fn each_level_is_seated_once_with_its_stack() {
        let session = 0x1000 as *mut c_void;
        let mut b = backing(3);
        let bytes = b.len() * 8;
        let p = b.as_mut_ptr().cast::<c_void>();
        let owner = 0x3000 as *mut c_void;
        let h = unsafe { scheduler_init(p, bytes, 0, 3, 7, session, owner) }.unwrap();
        assert_eq!(unsafe { nros_cpp_scheduler_level_count(h) }, 3);
        let (head, seats) = unsafe { scheduler_parts(h) }.unwrap();
        assert_eq!(
            (head.core, head.domain_id, head.session, head.owner),
            (0, 7, session, owner)
        );
        // Every seat starts as its level's polling worker.
        assert!(
            seats
                .iter()
                .enumerate()
                .all(|(i, s)| s.worker.band() == nros_node::executor::Band::ALL
                    && s.waiter.is_none()
                    && i < 3)
        );
        let e1 = 0x2000 as *mut c_void;
        assert_eq!(
            seat_level(seats, 1, e1, 12_288, core::ptr::null()),
            NROS_CPP_RET_OK
        );
        assert_eq!(
            seat_level(seats, 1, e1, 1, core::ptr::null()),
            NROS_CPP_RET_ALREADY_EXISTS
        );
        assert_eq!(
            seat_level(seats, 3, e1, 1, core::ptr::null()),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(unsafe { nros_cpp_scheduler_level_executor(h, 1) }, e1);
        assert_eq!(
            unsafe { nros_cpp_scheduler_level_stack_bytes(h, 1) },
            12_288
        );
        assert_eq!(unsafe { nros_cpp_scheduler_level_stack_bytes(h, 0) }, 0);
        assert_eq!(unsafe { nros_cpp_scheduler_level_stack_bytes(h, 9) }, 0);
    }
}

/// phase-509 P7 (RFC-0108 D8) -- the level and liveness FFI.
#[cfg(test)]
mod level_tests {
    use super::*;

    /// A runner's sched task array, as C lays it out: the priority sits inside a
    /// larger element.
    #[repr(C)]
    struct Spec {
        name: *const u8,
        priority: i64,
        stack_bytes: usize,
    }

    fn spec(priority: i64) -> Spec {
        Spec {
            name: core::ptr::null(),
            priority,
            stack_bytes: 0,
        }
    }

    /// The level query matches the derivation: each sched task's level is its
    /// urgency order (`nros codegen entry`'s `NROS_ENTRY_LEVEL_OF_<node>`
    /// rule), read through the runner's own array.
    #[test]
    fn a_sched_tasks_level_is_read_from_the_runners_array() {
        let sched_tasks = [spec(6), spec(5), spec(8)];
        let level = |i| unsafe {
            nros_cpp_sched_task_level(
                &sched_tasks[0].priority,
                core::mem::size_of::<Spec>(),
                sched_tasks.len(),
                i,
                true,
            )
        };
        assert_eq!([level(0), level(1), level(2)], [1, 0, 2]);
        assert_eq!(level(3), -1, "out of range");
        assert_eq!(
            unsafe { nros_cpp_sched_task_level(core::ptr::null(), 8, 1, 0, true) },
            -1
        );
    }

    /// The alive aggregate is false while one level has not checked in. Two
    /// levels; only level 1 is checked in here (an executor at level 0 in a
    /// sibling test may check in level 0 at any time, which cannot make the
    /// aggregate true without level 1).
    #[test]
    fn the_alive_aggregate_waits_for_every_level() {
        assert_eq!(nros_cpp_set_level_count(0), NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(nros_cpp_set_level_count(2), NROS_CPP_RET_OK);
        assert_eq!(nros_cpp_level_count(), 2);
        // Drain whatever a sibling left, then make sure level 1 is missing.
        let _ = nros_cpp_levels_take_alive();
        assert!(!nros_cpp_levels_alive() || nros_node::executor::level_spins(1) > 0);
        let mut us = 0u32;
        if nros_node::executor::level_spins(1) == 0 {
            assert_eq!(
                unsafe { nros_cpp_level_last_spin_us(1, &mut us) },
                NROS_CPP_RET_NOT_FOUND
            );
            assert!(!nros_cpp_levels_take_alive(), "level 1 has not checked in");
        }
    }
}

/// Issue 3065: this crate's lib test binary runs its tests as threads, so the
/// `nros_rmw::sync::Mutex` it reaches must be a real lock (`sync-spin`, from
/// this crate's dev-dependencies), not the single-thread `RefCell` fallback.
/// The fallback panics `already borrowed` when a second thread enters while
/// the first holds it, which is exactly the step below; a real lock waits.
#[cfg(test)]
mod rmw_mutex_is_a_lock_in_tests {
    extern crate std;

    #[test]
    fn a_second_thread_waits_for_the_rmw_mutex_instead_of_panicking() {
        use std::sync::{Arc, Barrier};
        static M: nros_rmw::sync::Mutex<u32> = nros_rmw::sync::Mutex::new(0);
        let inside = Arc::new(Barrier::new(2));
        let holder = {
            let inside = inside.clone();
            std::thread::spawn(move || {
                M.with(|v| {
                    inside.wait();
                    std::thread::sleep(core::time::Duration::from_millis(20));
                    *v += 1;
                });
            })
        };
        // The holder is inside `with` now, and stays there for 20 ms.
        inside.wait();
        M.with(|v| *v += 1);
        holder.join().expect("the holding thread");
        assert_eq!(M.with(|v| *v), 2, "nros-cpp: both increments landed");
    }
}

#[cfg(all(test, feature = "rmw-cffi"))]
mod callback_rank_ffi_tests {
    use super::*;

    /// A refusal to split a callback group reaches C++ as
    /// `NROS_CPP_RET_INVALID_ARGUMENT`, like every other bad binding.
    #[test]
    fn a_group_split_refusal_is_an_invalid_argument() {
        let err = nros_node::NodeError::CallbackGroupSplit {
            group: nros_node::CallbackGroupRef::DEFAULT,
        };
        assert_eq!(node_error_to_cpp_ret(err), NROS_CPP_RET_INVALID_ARGUMENT);
    }

    /// Both rank entry points refuse a handle that is not an executor context
    /// and a missing name, before touching anything.
    #[test]
    fn the_rank_entry_points_refuse_bad_arguments() {
        // SAFETY: a null handle is refused by the context check.
        let rc = unsafe { nros_cpp_bind_callback_rank(core::ptr::null_mut(), 0, 1) };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        // SAFETY: the null name is refused before the handle is read.
        let rc = unsafe {
            nros_cpp_bind_group_rank(
                core::ptr::null_mut(),
                core::ptr::null(),
                core::ptr::null(),
                c"ctrl".as_ptr(),
                1,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        // SAFETY: a null handle is refused by the context check.
        let rc = unsafe {
            nros_cpp_bind_group_rank(
                core::ptr::null_mut(),
                c"n".as_ptr(),
                core::ptr::null(),
                c"ctrl".as_ptr(),
                1,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
    }
}
