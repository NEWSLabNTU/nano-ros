//! Error types and return codes for the C API.

use core::ffi::c_int;

/// Return type for nros C API functions.
///
/// NOT value-compatible with `rcl_ret_t` — only `OK` (0) agrees.
///
/// CORRECTED 2026-09-04. This said "Compatible with rcl_ret_t
/// for familiarity", which is false for five of six shared codes: ours are
/// NEGATIVE where rcl's are positive.
///
/// | code | ours | rcl |
/// | --- | ---: | ---: |
/// | OK | 0 | 0 |
/// | ERROR | -1 | 1 |
/// | TIMEOUT | -2 | 2 |
/// | UNSUPPORTED | -16 | 3 |
/// | INVALID_ARGUMENT | -3 | 11 |
/// | NOT_INIT | -7 | 101 |
///
/// A ported `if (ret == RCL_RET_TIMEOUT)` compiled against the old comment and
/// never matched — the "compiles and differs" shape the adoption rule forbids, arriving
/// through a doc comment rather than a signature.
///
/// `<rclc/detail/rcl_compat.h>` maps rcl's constant SPELLINGS onto these values. The
/// values are deliberately NOT renumbered: doing so would silently flip the
/// meaning of every stored return code across the C, C++ and Rust FFI seams.
pub type rcl_ret_t = c_int;

/// Success
pub const RCL_RET_OK: rcl_ret_t = 0;

/// Generic error
pub const RCL_RET_ERROR: rcl_ret_t = -1;

/// Timeout occurred
pub const RCL_RET_TIMEOUT: rcl_ret_t = -2;

/// Invalid argument passed
pub const RCL_RET_INVALID_ARGUMENT: rcl_ret_t = -3;

/// Resource not found
pub const RCLC_RET_NOT_FOUND: rcl_ret_t = -4;

/// Resource already exists
pub const RCLC_RET_ALREADY_EXISTS: rcl_ret_t = -5;

/// Resource limit reached (e.g., max handles)
pub const RCLC_RET_FULL: rcl_ret_t = -6;

/// Not initialized
pub const RCL_RET_NOT_INIT: rcl_ret_t = -7;

/// Bad sequence (e.g., wrong order of operations)
pub const RCLC_RET_BAD_SEQUENCE: rcl_ret_t = -8;

/// The entity's node reference no longer names a live binding.
///
/// Returned when an entity is used or finalised after `rcl_node_fini` retired
/// the slot it was created on. Before W4 the entity held a raw
/// `*const rcl_node_t` that nothing dereferenced, so this case SUCCEEDED
/// silently; the identity makes it detectable. Distinct from
/// `RCL_RET_NOT_INIT` (never initialised) and `RCLC_RET_BAD_SEQUENCE`
/// (initialised, wrong order) because the remedy differs: the node outlived by
/// this entity has to be finalised LAST.
pub const RCLC_RET_STALE_NODE: rcl_ret_t = -17;

/// rcl_action's `RCL_RET_ACTION_GOAL_ACCEPTED` (rcl: 2100): what
/// an rclc goal callback (`rclc_action_server_handle_goal_callback_t`) returns
/// to accept a goal. Negative like every code here; the SPELLING is the
/// contract (see [`rcl_ret_t`]).
pub const RCL_RET_ACTION_GOAL_ACCEPTED: rcl_ret_t = -18;

/// rcl_action's `RCL_RET_ACTION_GOAL_REJECTED` (rcl: 2101): what an rclc goal
/// callback returns to reject a goal. Any other return rejects it too, as in
/// rclc.
pub const RCL_RET_ACTION_GOAL_REJECTED: rcl_ret_t = -19;

/// rclc's `RCLC_RET_ACTION_WAIT_RESULT_REQUEST` (rclc: 2104): from
/// `rclc_action_send_result` when the goal is not executing or canceling yet.
pub const RCLC_RET_ACTION_WAIT_RESULT_REQUEST: rcl_ret_t = -20;

/// `nros_slot_claim`: the class has no free slot. Counted as a refusal, the
/// sizing signal: the image reserves too few slots of that class.
pub const RCLC_RET_SLOT_EXHAUSTED: rcl_ret_t = -21;

/// `nros_slot_claim`: a slot was free, and every attempt to take it lost a
/// race to another claim or release. The caller may retry.
pub const RCLC_RET_SLOT_CONTENDED: rcl_ret_t = -22;

/// Service call failed
pub const RCLC_RET_SERVICE_FAILED: rcl_ret_t = -9;

/// Publish failed
pub const RCLC_RET_PUBLISH_FAILED: rcl_ret_t = -10;

/// Subscription failed
pub const RCLC_RET_SUBSCRIPTION_FAILED: rcl_ret_t = -11;

/// Operation not allowed (e.g., goal not in correct state)
pub const RCLC_RET_NOT_ALLOWED: rcl_ret_t = -12;

/// Request was rejected (e.g., goal rejected by server)
pub const RCLC_RET_REJECTED: rcl_ret_t = -13;

/// Operation not yet ready (e.g., async response still pending).
/// Caller should spin the executor and try again.
pub const RCLC_RET_TRY_AGAIN: rcl_ret_t = -14;

/// Reentrant call detected — a blocking helper (`rclc_client_call`,
/// `rclc_action_send_goal`, `rclc_action_get_result`) was called from
/// inside a dispatch callback. These functions internally call
/// `rclc_executor_spin_some`, which is not reentrant.
pub const RCLC_RET_REENTRANT: rcl_ret_t = -15;

/// The active backend does not implement this operation. Status-event
/// setters return this until backend wiring lands per
/// phase (109+).
pub const RCL_RET_UNSUPPORTED: rcl_ret_t = -16;

/// A publish refused because the serialized sample is larger than its message
/// type's stated bound: the size every receiver of the type is built to hold,
/// so the sample is refused here instead of being lost silently at a receiver.
/// A type that states no bound is never refused.
pub const RCLC_RET_EXCEEDS_BOUND: rcl_ret_t = -23;
