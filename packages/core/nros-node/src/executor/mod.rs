//! Embedded executor with build-time configured arena.
//!
//! Provides `Executor` and `Node` that work with the compile-time
//! selected RMW backend (zenoh, XRCE-DDS, or C FFI).
//!
//! # Example
//!
//! ```ignore
//! use nros_node::executor::*;
//! use std_msgs::msg::Int32;
//!
//! let config = ExecutorConfig::from_env().node_name("my_node");
//! let mut executor = Executor::open(&config)?;
//! let mut node = executor.create_node("my_node")?;
//!
//! let publisher = node.create_publisher::<Int32>("/chatter")?;
//! publisher.publish(&Int32 { data: 42 })?;
//!
//! loop {
//!     executor.spin_once(core::time::Duration::from_millis(10));
//! }
//! ```

#[cfg(any(has_rmw, test))]
pub mod action_core;
#[cfg(any(has_rmw, test))]
mod arena;
// Phase 579 W3a -- a device as an event source, and its completion handle.
#[cfg(any(has_rmw, test))]
mod device;
// phase-412 #4 — the compile-time half of "is the arena big enough?". Not
// `has_rmw`-gated: it reads only `config`, and the check it carries must run in
// every compilation of this crate, whatever the backend.
pub mod arena_oracle;
// phase-392 W6 — the named `.bss` static the `alloc` convenience constructors
// serve their backing from. `alloc`-gated because it exists to replace a
// `Box::leak`: a no-alloc entry already supplies its own `static` through
// `open_in`, and reserving a second one there would be pure waste in exactly
// the images this campaign is about.
#[cfg(all(any(has_rmw, test), feature = "alloc"))]
mod backing;
// issue 1571 — the spawned sched tasks' half of the same machinery: the ENTRY owns
// the static (it knows the tier count), boards hand each tier a slot.
#[cfg(all(any(has_rmw, test), feature = "alloc"))]
pub use backing::{
    EXECUTOR_BACKING_DEFAULT_U64S, SCHED_TASK_TCB_U64S, SchedTaskBackingShort,
    SchedTaskExecutorBacking, SchedTaskExecutorBackingSlot, SchedTaskMemory, SchedTaskMemoryRaw,
    SchedTaskMemorySet, SchedTaskSetupGate, SchedTaskSetupGuard, check_sched_task_executor_backing,
};
// Phase 8 (autoware-safety-island `docs/design/callback_tracing.rst`) —
// callback-level dispatch tracing. Same gating shape as `wake_probe`, for the
// same reason: hot-path hooks that must vanish in production. The module ALSO
// self-gates (`#![cfg(feature = "trace-callbacks")]`), so the call sites use
// paired stubs rather than naming it directly.
#[cfg(all(any(has_rmw, test), feature = "trace-callbacks"))]
pub mod callback_trace;
// GitHub #7073 -- the portable trace recorder (RFC-0142 D7): a timestamped
// RAM ring, installed as the default sink where no platform recorder is.
#[cfg(all(any(has_rmw, test), feature = "trace-ring"))]
pub mod trace_ring;
// issue 2641 -- the application's trace markers. UNGATED: the id range check
// runs in every build, and only the emission needs `callback_trace`.
pub mod trace_marker;
// #6328 (RFC-0151 D10) -- per-callback counters, filled from the clock reads
// the dispatch already makes. UNGATED: they are for the images that cannot
// afford tracing.
pub mod callback_counters;
pub use callback_counters::{CallbackCounters, ResponseFrom};
// phase-463 W7 — the host profile (`profile-mode`, host-only: it needs `std`
// and no RTOS umbrella resolves it).
#[cfg(all(any(has_rmw, test), feature = "profile-mode"))]
pub mod profile;
// phase-457 W5 (issue 1522) — the shape a DECLARED subscription lowers to.
// UNGATED on purpose: the executor half needs an RMW seam, but the recorder
// half runs in a probe that opens no executor, and both must read the same
// enum.
pub mod declared_shape;
#[cfg(any(has_rmw, test))]
mod handles;
// A streamed publish to a backend with no native stream, staged in a frame of
// the image's message buffer (GitHub #7862).
#[cfg(any(has_rmw, test))]
pub mod streamed;
// issue 0669 / phase-359 W10 — `pub mod handoff` stood here. `Handoff<M, N>`
// was optional sugar over `Arc<Mutex<heapless::Vec<M, N>>>` for the
// cross-priority bridge pattern (phase-104.E.3), it was `std`-gated on
// `std::sync::Mutex` alone, and it had no consumer anywhere in the tree — not
// one call site in `packages/` or `examples/` since it landed. Deleted rather
// than ported: the only portable mutex reachable from here costs a `spin`
// dependency edge on every build of this crate (measured: `spin` is in NO
// board's graph today), and an API with no consumer has no evidence its shape
// is the right one. The pattern it wrapped is six lines and is written out in
// issue 0669.
#[cfg(any(has_rmw, test))]
pub mod monitor;
#[cfg(any(has_rmw, test))]
mod node;
#[cfg(any(has_rmw, test))]
pub use node::fit_runtime_qos;
#[cfg(any(has_rmw, test))]
pub mod node_record;
// Issue 2739.
/// `$NROS_NODE_NAME` / `$NROS_NODE_NAMESPACE`, applied to every node.
pub mod env_identity;
#[cfg(any(has_rmw, test))]
mod node_wake;
// phase-436 -- one backend wake slot shared by every executor over a session.
#[cfg(any(all(feature = "alloc", feature = "rmw-cffi"), test))]
pub(crate) mod wake_fanout;
// phase-397 W2 -- the per-entity wake: an arrival names its slot and owner.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
pub(crate) mod entity_wake;
#[cfg(any(has_rmw, test))]
/// Installing a port's park primitive, with the wake-object
/// constraint stated once instead of per board.
pub mod port_park;
// phase-359 W10 — the allocate/spawn/join helper moved to
// `nros_platform_api::task`, beside the ABI it wraps, once `nros-cpp` became a
// third caller. Reached through a `use` below rather than a module here.
#[cfg(any(has_rmw, test))]
pub(crate) mod ready_set;
// phase-457 W3 — the per-endpoint half of `registration_path`, reported by the
// one site that knows it. Behind a feature only a metadata probe turns on.
#[cfg(feature = "registration-observer")]
pub mod registration_observer;
pub mod sched_context;
// Issue 1971 -- the image's launch remap table, one `const` table in flash
// that every executor reads (RFC-0107 step 1). No RMW: it is plain data.
pub mod launch_remap;
pub mod session_props;

/// The executor's lock.
pub mod exec_lock;
// phase-509 P7 (RFC-0108 D8) -- each executor's level and the image's per-level
// liveness. Plain atomics, no RMW: every build carries it.
pub mod level_liveness;
pub use level_liveness::{
    MAX_LEVELS, every_level_alive, level_count, level_last_spin_us, level_spins, sched_task_level,
    sched_task_level_by, set_level_count, take_every_level_alive,
};
// phase-509 P6 (RFC-0108 D3/D7) -- the per-core scheduler and the per-level
// worker the executor's dispatcher splits into.
#[cfg(any(has_rmw, test))]
pub(crate) mod scheduler;
#[cfg(any(has_rmw, test))]
pub(crate) mod spin;
// Issue 2146 -- deferred dispatch for a hand-written host (RFC-0112 D2).
#[cfg(any(has_rmw, test))]
mod deferred;
#[cfg(any(has_rmw, test))]
pub(crate) mod spsc_ring;
#[cfg(any(has_rmw, test))]
mod storage;
#[cfg(any(has_rmw, test))]
pub(crate) mod triple_buffer;
// Issue 2541 -- callback slot masks wider than one `u64`.
pub(crate) mod slot_mask;
mod types;
#[cfg(all(any(has_rmw, test), feature = "wake-latency-probe"))]
pub mod wake_probe;
// GitHub #7830 -- the executor's own monitor-check and pass-chores timing.
#[cfg(all(any(has_rmw, test), feature = "pass-timing-probe"))]
pub mod pass_probe;
// GitHub #6832 -- the executor's statement of its wake sources (RFC-0150
// P-wake), copied by the metadata probe.
pub mod wake_sources;
// GitHub #6820 -- the executor's statement of how it holds its lock across a
// pass's tail (RFC-0150 P-lock), copied by the metadata probe.
pub mod pass_tail;

#[cfg(any(has_rmw, test))]
pub mod action;

/// The sealed trait the C/C++ shims import for the
/// executor's FFI entry points. `nros` does not re-export it.
#[cfg(any(has_rmw, test))]
pub mod ffi;

// MockSession-based tests. Disabled when any rmw-* feature is active because
// feature unification under `cargo test --workspace` flips `ConcreteSession`
// to a real backend handle (e.g. UorbSession when rmw-uorb is on transitively
// via the workspace), breaking the type signatures the tests expect.
// `feature = "alloc"` is part of the gate, not decoration. The crate is
// `#![no_std]`; `tests.rs` uses `std::` in 155 places (in scope because
// `lib.rs` brings `std` in under `cfg(test)`) and calls `from_session`, which
// is itself `#[cfg(feature = "alloc")]`. Without the
// feature in the gate, a plain `cargo test -p nros-node` compiles this module
// into a no_std crate and produces 252 errors, 192 of them "cannot find module
// or crate `std`" — an incomprehensible wall for anyone running the obvious
// command, and unrelated to whatever they were changing.
//
// These tests genuinely need a host: they spawn threads, sleep, and read the
// wall clock. Gating them is not hiding coverage, it is declaring what they
// already required. `cargo test -p nros-node --features alloc` runs them; the
// test harness has `std` whatever the features say (phase-359 W10).
// phase-515 R10 -- the deprecated `Executor` parameter forms keep their tests
// for the release they remain.
#[allow(deprecated)]
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
mod tests;

// phase-444 — the two `wait_for_*` decisions, in their own file rather
// than appended to `tests.rs`. Same gate, same fixture (`MockSession`);
// separate because what they pin is a CONTRACT choice, not executor
// mechanics, and a reader looking for "why does Unsupported not wait?"
// should not have to find it inside a 10 000-line file.
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
mod graph_wait_tests;

// issue 2981 — the one way a test cancels a running spin from a peer thread.
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
pub(crate) mod cancel_peer;

// Flat re-exports so users write `executor::Executor` etc.
#[cfg(any(has_rmw, test))]
pub use action::{
    ActionClientRawHandle, ActionServerHandle, ActionServerRawHandle, RawActionClientSpec,
    RawActionServerSpec,
};
#[cfg(any(has_rmw, test))]
pub use action_core::{ActionClientCore, ActionServerCore, RawActiveGoal, action_channel_type};
// phase-430 W4 — DEFINED in `crate::timer` (ungated) and re-exported here, so
// `nros_node::executor::TimerClockSource` keeps resolving for every caller
// phase-425 wrote while the declarative metadata layer, which builds with no
// transport, can name the same enum instead of inventing a second one.
pub use crate::timer::{TimerCallInfo, TimerClockSource};
#[cfg(any(has_rmw, test))]
pub use arena::TimerOverrunPolicy;
#[cfg(any(has_rmw, test))]
pub use device::{Completion, CompletionCell};
#[cfg(any(has_rmw, test))]
pub use handles::*;
#[cfg(any(has_rmw, test))]
// `Node` joined this line in 2026-09-12 (issue 1351). It was the only one of
// the three that `mod node` kept to itself, and it was not a smaller surface for
// it: `Executor::node_mut` is `pub` and RETURNS a `Node`, the `nros` crate's
// own first doc example is `executor.node_mut(node).create_publisher::<Int32>(…)`,
// and 15 in-tree binaries call its methods. What the missing `pub use` bought
// was that the type had no PATH — a user could call all ~25 methods and could
// not write `fn setup(ctx: &mut Node)` to factor two of them out, and the
// Rust parity extractor (which walks the umbrella's reachable surface) had never
// produced a single row for any of them.
pub use node::{CallbackGroup, Node, NodeHandle};
#[cfg(any(has_rmw, test))]
pub use node_record::{NodeBuilder, NodeId, NodeRecord};
#[cfg(any(has_rmw, test))]
pub use spin::Executor;
#[cfg(any(has_rmw, test))]
pub use spin::SubscriptionDeadlineHandlerC;
// phase-509 P9b item 2 -- a band worker over a shared executor.
#[cfg(any(has_rmw, test))]
pub use scheduler::{Band, BandWaitFn, BandWaiter, BandWorker, WorkerWakeFn};
// phase-436 — the wake-source seam's types. `Executor::last_park` RETURNS a
// `WakeSourceId` and `register_wake_source` / `set_park_primitive` TAKE the two
// fn-pointer types, so all four are already public API; without these a caller
// outside the crate could receive a value it cannot name or match on.
pub use launch_remap::{BadLaunchRemap, LaunchRemap, launch_remaps, set_launch_remaps};
pub use session_props::{
    BadSessionProperties, MAX_SESSION_PROPERTIES, SessionProperty, lent_session_properties,
    session_properties, set_session_properties, stated_session_mode, with_session_properties,
};
#[cfg(any(has_rmw, test))]
pub use spin::SessionHandle;
#[cfg(all(any(has_rmw, test), feature = "rmw-cffi"))]
pub use spin::SessionSpec;
#[cfg(any(has_rmw, test))]
pub use spin::{
    MAX_WAKE_SOURCES, NextDeadlineFn, PARK_EXPIRED, PARK_SIGNALLED, PARK_YIELDED, ParkUntilFn,
    RemapRefused, WakeHookFn, WakeSourceId, set_spin_stop_query,
};
#[cfg(any(has_rmw, test))]
pub use storage::{
    ExecutorInlineStorage, ExecutorSizing, INLINE_BACKING_U64S, INLINE_SIZING, OwnedSessionSlot,
    RegionUnit, RegionUnits, executor_storage_layout, executor_storage_layout_with,
    executor_storage_u64_len, levels_backing_bytes, levels_executor_sizing,
    sched_task_backing_bytes, sched_task_executor_sizing, sched_task_sizing,
};
pub use types::*;
