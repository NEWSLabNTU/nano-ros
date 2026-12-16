//! ROS 2 Action types
//!
//! Actions provide asynchronous goal-based communication with feedback.
//! An action client sends a goal to an action server, which executes the goal
//! and provides feedback during execution and a result upon completion.
//!
//! ## Action Communication Pattern
//!
//! Actions use 5 underlying communication channels:
//! - `send_goal` service: Submit a new goal
//! - `cancel_goal` service: Request cancellation
//! - `get_result` service: Retrieve final result
//! - `feedback` topic: Progress updates during execution
//! - `status` topic: Goal state transitions
//!
//! ## Example
//!
//! ```text
//! use nros_core::{RosAction, GoalStatusCode};
//!
//! // Define an action type
//! struct Fibonacci;
//!
//! impl RosAction for Fibonacci {
//!     type Goal = FibonacciGoal;
//!     type Result = FibonacciResult;
//!     type Feedback = FibonacciFeedback;
//!
//!     const ACTION_NAME: &'static str = "example_interfaces::action::dds_::Fibonacci_";
//!     const ACTION_HASH: &'static str = "...";
//! }
//! ```

use crate::types::RosMessage;
use core::fmt;
use nros_serdes::{CdrReader, CdrWriter, DeserError, Deserialize, SerError, Serialize};

/// Trait for ROS 2 action types
///
/// This trait defines the associated types and metadata for a ROS 2 action.
/// Actions consist of three user-facing message types plus five action-protocol
/// envelope types used on the wire:
///
/// User-facing:
/// - `Goal`: Sent by client to initiate the action
/// - `Result`: Returned by server when action completes
/// - `Feedback`: Sent by server during execution to report progress
///
/// Wire envelopes (auto-emitted by `nros generate rust`):
/// - `SendGoalRequest` / `SendGoalResponse`: `<Action>_SendGoal` service shape
/// - `GetResultRequest` / `GetResultResponse`: `<Action>_GetResult` service shape
/// - `FeedbackMessage`: `<Action>_FeedbackMessage` topic shape
pub trait RosAction: Sized {
    /// Goal message sent by client to initiate the action
    type Goal: RosMessage;

    /// Result message returned by server upon completion
    type Result: RosMessage + Default;

    /// Feedback message sent by server during execution
    type Feedback: RosMessage;

    /// `<Action>_SendGoal_Request` service envelope (wire-level send-goal request)
    type SendGoalRequest: RosMessage;

    /// `<Action>_SendGoal_Response` service envelope (wire-level send-goal reply)
    type SendGoalResponse: RosMessage;

    /// `<Action>_GetResult_Request` service envelope (wire-level get-result request)
    type GetResultRequest: RosMessage;

    /// `<Action>_GetResult_Response` service envelope (wire-level get-result reply)
    type GetResultResponse: RosMessage;

    /// `<Action>_FeedbackMessage` topic envelope (wire-level feedback message)
    type FeedbackMessage: RosMessage;

    /// Action type name (e.g., "example_interfaces::action::dds_::Fibonacci_")
    const ACTION_NAME: &'static str;

    /// Type hash for discovery (RIHS format)
    const ACTION_HASH: &'static str;

    /// RIHS hash of the `<Action>_SendGoal` SERVICE — the value a stock
    /// `rmw_zenoh_cpp` client puts in the send_goal service keyexpr, distinct
    /// from [`ACTION_HASH`](Self::ACTION_HASH). A nano-ros action server must
    /// advertise it (not the action hash) or a ROS 2 client's `send_goal` query
    /// keyexpr won't match the server's queryable (issue #0292). Generated
    /// `impl RosAction` sets the real per-action value on Iron+; the default
    /// keeps the historical (action-hash) behavior for hand-written impls and
    /// Humble (where the placeholder hash makes all channels equal anyway).
    const SEND_GOAL_SERVICE_HASH: &'static str = Self::ACTION_HASH;

    /// RIHS hash of the `<Action>_GetResult` SERVICE (issue #0292; see
    /// [`SEND_GOAL_SERVICE_HASH`](Self::SEND_GOAL_SERVICE_HASH)).
    const GET_RESULT_SERVICE_HASH: &'static str = Self::ACTION_HASH;

    /// RIHS hash of the standard `action_msgs/srv/CancelGoal` SERVICE, which
    /// every action's `cancel_goal` endpoint is keyed on (issue 1913). The same
    /// value for every action, but `nros-core` cannot name `action_msgs`, so the
    /// generated impl carries it. Default as for
    /// [`SEND_GOAL_SERVICE_HASH`](Self::SEND_GOAL_SERVICE_HASH).
    const CANCEL_GOAL_SERVICE_HASH: &'static str = Self::ACTION_HASH;

    /// RIHS hash of the standard `action_msgs/msg/GoalStatusArray`, which every
    /// action's `status` topic is keyed on (issue 1913).
    const STATUS_MESSAGE_HASH: &'static str = Self::ACTION_HASH;

    /// Register the fixed ROS 2 action-protocol message types this action needs
    /// at runtime beyond its own 8 envelopes — the `action_msgs` types the
    /// cancel/status plumbing serializes (`CancelGoal_{Request,Response}`,
    /// `GoalStatusArray`). The 8 `RosAction`-associated envelopes are registered
    /// generically by the executor (`register_type::<A::Goal>()` …); these three
    /// are NOT associated types (they live in `action_msgs`, which `nros-core`
    /// cannot name), so the generated `impl RosAction` overrides this to register
    /// them with the active RMW backend.
    ///
    /// Default: no-op (`Ok(())`) — keeps every existing `impl RosAction` valid
    /// (RFC-0044 / phase-244 E3, non-breaking). Returns `Err(())` on a backend
    /// registration failure; the caller maps it onto its own error type
    /// (`nros-core` cannot name `nros-node::NodeError`).
    // Unit error is deliberate — `nros-core` sits below `nros-node` and cannot
    // name `NodeError`; the caller re-maps `Err(())` onto its own type.
    #[allow(clippy::result_unit_err)]
    fn register_protocol_types() -> Result<(), ()> {
        Ok(())
    }
}

/// Goal status states -- rclrs's `GoalStatusCode`.
///
/// These states match `action_msgs/msg/GoalStatus` from ROS 2. It was
/// `GoalStatus`, which is a deprecated alias for one release; rclrs gives that
/// name to the `{code, goal_id, stamp}` record, which here is
/// [`GoalStatusStamped`].
/// A goal progresses through these states during its lifecycle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(i8)]
pub enum GoalStatusCode {
    /// Status has not been set
    #[default]
    Unknown = 0,
    /// Goal has been accepted and is awaiting execution
    Accepted = 1,
    /// Goal is currently being executed
    Executing = 2,
    /// Goal is in the process of being canceled
    Canceling = 3,
    /// Goal completed successfully
    Succeeded = 4,
    /// Goal was canceled before completion
    Canceled = 5,
    /// Goal was aborted due to an error
    Aborted = 6,
}

impl GoalStatusCode {
    /// Check if the goal is in a terminal state (completed, canceled, or aborted)
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            GoalStatusCode::Succeeded | GoalStatusCode::Canceled | GoalStatusCode::Aborted
        )
    }

    /// Check if the goal is still active (accepted, executing, or canceling)
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            GoalStatusCode::Accepted | GoalStatusCode::Executing | GoalStatusCode::Canceling
        )
    }

    /// Convert from i8 value
    pub fn from_i8(value: i8) -> Option<Self> {
        match value {
            0 => Some(GoalStatusCode::Unknown),
            1 => Some(GoalStatusCode::Accepted),
            2 => Some(GoalStatusCode::Executing),
            3 => Some(GoalStatusCode::Canceling),
            4 => Some(GoalStatusCode::Succeeded),
            5 => Some(GoalStatusCode::Canceled),
            6 => Some(GoalStatusCode::Aborted),
            _ => None,
        }
    }
}

impl fmt::Display for GoalStatusCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GoalStatusCode::Unknown => write!(f, "UNKNOWN"),
            GoalStatusCode::Accepted => write!(f, "ACCEPTED"),
            GoalStatusCode::Executing => write!(f, "EXECUTING"),
            GoalStatusCode::Canceling => write!(f, "CANCELING"),
            GoalStatusCode::Succeeded => write!(f, "SUCCEEDED"),
            GoalStatusCode::Canceled => write!(f, "CANCELED"),
            GoalStatusCode::Aborted => write!(f, "ABORTED"),
        }
    }
}

impl Serialize for GoalStatusCode {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        writer.write_i8(*self as i8)
    }
}

impl Deserialize for GoalStatusCode {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        let value = reader.read_i8()?;
        GoalStatusCode::from_i8(value).ok_or(DeserError::InvalidData)
    }
}

/// Unique identifier for a goal -- rclrs's `GoalUuid`.
///
/// This is a 128-bit UUID matching `unique_identifier_msgs/msg/UUID`. It was
/// `GoalId`, which is a deprecated alias for one release.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct GoalUuid {
    /// UUID bytes in standard format
    pub uuid: [u8; 16],
}

impl GoalUuid {
    /// Length of the goal UUID in bytes (ROS 2 `unique_identifier_msgs/UUID`).
    pub const UUID_LEN: usize = 16;

    /// Length of any CDR length-prefix preceding the goal UUID bytes — **zero**.
    ///
    /// ROS 2 carries the goal id as `unique_identifier_msgs/UUID`, a fixed
    /// `uint8[16]` array; CDR fixed arrays have **no** length prefix, so the goal
    /// UUID sits directly after the CDR header. Pre-233.6 the action framing
    /// wrote a `u32(16)` sequence prefix here (this const was `4`), which
    /// self-matched nano-ros peers but added 4 bytes a real `rcl_action` peer
    /// rejects. Kept as a named `0` (rather than deleted) so the C/C++/Cyclone
    /// framing calcs that read `CDR_HEADER_LEN + SEQ_PREFIX_LEN + UUID_LEN` stay
    /// correct after the migration.
    pub const SEQ_PREFIX_LEN: usize = 0;

    /// Create a new GoalUuid from UUID bytes
    pub const fn new(uuid: [u8; 16]) -> Self {
        Self { uuid }
    }

    /// Create a zero/null GoalUuid
    pub const fn zero() -> Self {
        Self { uuid: [0; 16] }
    }

    /// Check if this is a zero/null GoalUuid
    pub fn is_zero(&self) -> bool {
        self.uuid == [0; 16]
    }

    /// Create a GoalUuid from a simple counter (for testing/embedded use)
    ///
    /// This creates a deterministic UUID-like identifier from a counter value.
    /// Not a true UUID, but useful for embedded systems without random number generators.
    pub fn from_counter(counter: u64) -> Self {
        let mut uuid = [0u8; 16];
        // Put counter in last 8 bytes (big-endian)
        uuid[8..16].copy_from_slice(&counter.to_be_bytes());
        // Set version 4 (random) variant bits for compatibility
        uuid[6] = (uuid[6] & 0x0f) | 0x40; // Version 4
        uuid[8] = (uuid[8] & 0x3f) | 0x80; // Variant 1
        Self { uuid }
    }
}

impl Default for GoalUuid {
    fn default() -> Self {
        Self::zero()
    }
}

impl Serialize for GoalUuid {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        for byte in &self.uuid {
            writer.write_u8(*byte)?;
        }
        Ok(())
    }
}

impl Deserialize for GoalUuid {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        let mut uuid = [0u8; 16];
        for byte in &mut uuid {
            *byte = reader.read_u8()?;
        }
        Ok(Self { uuid })
    }
}

impl fmt::Debug for GoalUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Format as UUID string: xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx
        write!(
            f,
            "GoalUuid({:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x})",
            self.uuid[0],
            self.uuid[1],
            self.uuid[2],
            self.uuid[3],
            self.uuid[4],
            self.uuid[5],
            self.uuid[6],
            self.uuid[7],
            self.uuid[8],
            self.uuid[9],
            self.uuid[10],
            self.uuid[11],
            self.uuid[12],
            self.uuid[13],
            self.uuid[14],
            self.uuid[15]
        )
    }
}

impl fmt::Display for GoalUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.uuid[0],
            self.uuid[1],
            self.uuid[2],
            self.uuid[3],
            self.uuid[4],
            self.uuid[5],
            self.uuid[6],
            self.uuid[7],
            self.uuid[8],
            self.uuid[9],
            self.uuid[10],
            self.uuid[11],
            self.uuid[12],
            self.uuid[13],
            self.uuid[14],
            self.uuid[15]
        )
    }
}

/// Information about a goal
///
/// This matches `action_msgs/msg/GoalInfo` from ROS 2.
/// Contains the goal ID and timestamp when the goal was accepted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GoalInfo {
    /// Unique identifier for the goal
    pub goal_id: GoalUuid,
    /// Timestamp when the goal was accepted (nanoseconds since epoch)
    pub stamp_sec: i32,
    /// Nanosecond part of timestamp
    pub stamp_nanosec: u32,
}

impl GoalInfo {
    /// Create a new GoalInfo with the given ID and timestamp
    pub const fn new(goal_id: GoalUuid, stamp_sec: i32, stamp_nanosec: u32) -> Self {
        Self {
            goal_id,
            stamp_sec,
            stamp_nanosec,
        }
    }

    /// Create a GoalInfo with zero timestamp
    pub const fn with_id(goal_id: GoalUuid) -> Self {
        Self {
            goal_id,
            stamp_sec: 0,
            stamp_nanosec: 0,
        }
    }
}

impl Serialize for GoalInfo {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        self.goal_id.serialize(writer)?;
        writer.write_i32(self.stamp_sec)?;
        writer.write_u32(self.stamp_nanosec)?;
        Ok(())
    }
}

impl Deserialize for GoalInfo {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self {
            goal_id: GoalUuid::deserialize(reader)?,
            stamp_sec: reader.read_i32()?,
            stamp_nanosec: reader.read_u32()?,
        })
    }
}

/// Goal status with associated goal info
///
/// This matches `action_msgs/msg/GoalStatus` from ROS 2.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GoalStatusStamped {
    /// Goal information (ID and timestamp)
    pub goal_info: GoalInfo,
    /// Current status of the goal
    pub status: GoalStatusCode,
}

impl GoalStatusStamped {
    /// Create a new GoalStatusStamped
    pub const fn new(goal_info: GoalInfo, status: GoalStatusCode) -> Self {
        Self { goal_info, status }
    }
}

impl Serialize for GoalStatusStamped {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        self.goal_info.serialize(writer)?;
        writer.write_i8(self.status as i8)?;
        Ok(())
    }
}

impl Deserialize for GoalStatusStamped {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        let goal_info = GoalInfo::deserialize(reader)?;
        let status_val = reader.read_i8()?;
        let status = GoalStatusCode::from_i8(status_val).unwrap_or(GoalStatusCode::Unknown);
        Ok(Self { goal_info, status })
    }
}

/// `action_msgs/srv/CancelGoal` RPC return codes.
///
/// This is the *whole-request* outcome the server writes into the
/// `CancelGoal` reply — "did the cancel RPC succeed", not "is this one goal
/// being cancelled". These codes are the wire contract, so the discriminants
/// are fixed by `action_msgs`.
///
/// This type used to be called `CancelResponse`, which is the
/// name C ([`rclc_cancel_response_t`]) and C++ ([`nros::CancelResponse`]) both
/// use for the PER-GOAL accept/reject decision. Two concepts under one name is
/// how [`CancelResponse`] ended up being the type a per-goal cancel callback
/// returned: `CancelResponse::Ok` meant "cancel this goal", which reads as an
/// RPC status and is not one. C already named them apart
/// (`rclc_cancel_response_t` vs `rclc_cancel_return_code_t`); the Rust names
/// now follow it.
///
/// [`rclc_cancel_response_t`]: https://docs.rs/nros-c
/// [`nros::CancelResponse`]: CancelResponse
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(i8)]
pub enum CancelResponseCode {
    /// No error, goal(s) will be canceled
    #[default]
    Ok = 0,
    /// Goal was rejected (not cancelable or doesn't exist)
    Rejected = 1,
    /// Unknown goal ID
    UnknownGoal = 2,
    /// Goal is already in a terminal state
    GoalTerminated = 3,
}

impl CancelResponseCode {
    /// Convert from i8 value
    pub fn from_i8(value: i8) -> Option<Self> {
        match value {
            0 => Some(CancelResponseCode::Ok),
            1 => Some(CancelResponseCode::Rejected),
            2 => Some(CancelResponseCode::UnknownGoal),
            3 => Some(CancelResponseCode::GoalTerminated),
            _ => None,
        }
    }
}

impl Serialize for CancelResponseCode {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        writer.write_i8(*self as i8)
    }
}

impl Deserialize for CancelResponseCode {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        let value = reader.read_i8()?;
        CancelResponseCode::from_i8(value).ok_or(DeserError::InvalidData)
    }
}

/// Per-goal cancel decision returned from a server's cancel callback.
///
/// The twin of [`GoalResponse`] for the cancel path: the user is asked about
/// ONE goal and answers accept or reject. It never travels on the wire — the
/// server turns the answer into a [`CancelResponseCode`] plus a `goals_canceling`
/// entry when it writes the `CancelGoal` reply.
///
/// Discriminants match C's `rclc_cancel_response_t` (`RCLC_CANCEL_REJECT` = 0,
/// `RCLC_CANCEL_ACCEPT` = 1) and C++'s `nros::CancelResponse`, so the three
/// surfaces agree. `Reject` is the default because a zeroed or unanswered
/// decision must not cancel a goal nobody asked to cancel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(i8)]
pub enum CancelResponse {
    /// Do not cancel this goal.
    #[default]
    Reject = 0,
    /// Cancel this goal — it transitions to [`GoalStatusCode::Canceling`].
    Accept = 1,
}

impl CancelResponse {
    /// Convert from i8 value
    pub fn from_i8(value: i8) -> Option<Self> {
        match value {
            0 => Some(CancelResponse::Reject),
            1 => Some(CancelResponse::Accept),
            _ => None,
        }
    }
}

/// Goal accept/reject response codes
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(i8)]
pub enum GoalResponse {
    /// Goal was rejected
    #[default]
    Reject = 0,
    /// Goal was accepted and will be executed
    AcceptAndExecute = 1,
    /// Goal was accepted and is deferred
    AcceptAndDefer = 2,
}

impl GoalResponse {
    /// Convert from i8 value
    pub fn from_i8(value: i8) -> Option<Self> {
        match value {
            0 => Some(GoalResponse::Reject),
            1 => Some(GoalResponse::AcceptAndExecute),
            2 => Some(GoalResponse::AcceptAndDefer),
            _ => None,
        }
    }

    /// Check if the goal was accepted
    pub fn is_accepted(&self) -> bool {
        matches!(
            self,
            GoalResponse::AcceptAndExecute | GoalResponse::AcceptAndDefer
        )
    }
}

// phase-417 W4.b — `ActionServer<A>` and `ActionClient<A>`, two "type-level
// marker" structs each carrying `name()` / `action_type()` / `action_hash()`,
// were DELETED here. Measured reach before the deletion: ZERO references
// anywhere in the tree, and the names were UNREACHABLE through the `nros`
// facade, which re-exports `nros_node`'s live `ActionServer` / `ActionClient`
// under exactly those spellings. The ledger row
// `c:action_client_get_action_name` cited `nros_core::ActionServer::name` as
// Rust's half of the action-name accessor; it could not be called, so the
// claim was false (issue 1022's class). PR #806's precedent: in-tree-only
// reach, measured, so a hard delete rather than a deprecated forwarder.

/// The former name of [`GoalUuid`].
// phase-515 R8 took rclrs's name.
#[deprecated(
    since = "0.6.0",
    note = "renamed to `GoalUuid`, rclrs's name; use `GoalUuid`"
)]
pub type GoalId = GoalUuid;

/// The former name of [`GoalStatusCode`].
// phase-515 R8 took rclrs's name.
#[deprecated(
    since = "0.6.0",
    note = "renamed to `GoalStatusCode`, rclrs's name; use `GoalStatusCode`"
)]
pub type GoalStatus = GoalStatusCode;

/// The former name of [`CancelResponseCode`].
// phase-515 R8 took rclrs's name.
#[deprecated(
    since = "0.6.0",
    note = "renamed to `CancelResponseCode`, rclrs's name; use `CancelResponseCode`"
)]
pub type CancelReturnCode = CancelResponseCode;

// GitHub #6840.
/// A `GetResult_Response` written as ROS encodes it: ONE stream,
/// `{int8 status; Result result}`, the result's first member aligned only by
/// its own type right after the status. The generated `<A>_GetResult_Response`
/// serializes exactly this; this needs only the result type, so a caller that
/// knows `R` and not the action (the component runtime) writes the same bytes.
///
/// `writer` is a writer the caller opened with its encapsulation header (its
/// version decides XCDR1 or XCDR2). The DHEADER is written under XCDR2, as
/// the generated type does.
pub fn encode_get_result_response<R: Serialize>(
    writer: &mut CdrWriter,
    status: i8,
    result: &R,
) -> Result<(), SerError> {
    let mark = writer.begin_dheader()?;
    writer.write_i8(status)?;
    result.serialize(writer)?;
    writer.end_dheader(mark)
}

/// Decode a `GetResult_Response` written by [`encode_get_result_response`] or
/// by any ROS 2 typesupport: `reader` opened over the whole reply, header
/// included.
pub fn decode_get_result_response<R: Deserialize>(
    reader: &mut CdrReader,
) -> Result<(i8, R), DeserError> {
    let scope = reader.begin_dheader()?;
    let status = reader.read_i8()?;
    let result = R::deserialize(reader)?;
    reader.end_dheader(scope)?;
    Ok((status, result))
}

/// Set the status of a serialized `GetResult_Response` in place: the status
/// is the response's first member, at
/// [`first_member_offset`](nros_serdes::first_member_offset). Refuses a
/// representation with no fixed member offset rather than guess.
pub fn set_get_result_status(response: &mut [u8], status: i8) -> Result<(), DeserError> {
    let at = nros_serdes::first_member_offset(response)?;
    response[at] = status as u8;
    Ok(())
}

/// The status of a serialized `GetResult_Response`.
pub fn get_result_status(response: &[u8]) -> Result<i8, DeserError> {
    let at = nros_serdes::first_member_offset(response)?;
    Ok(response[at] as i8)
}

#[cfg(test)]
mod get_result_response_tests {
    // GitHub #6840 -- a `GetResult_Response` is ONE CDR stream,
    // `{int8 status; Result result}`. Each case below is a result shape, and
    // the bytes `encode_get_result_response` writes are compared with an
    // oracle that lays the same stream out by hand, from the XTypes
    // alignment rules alone: XCDR1 aligns a primitive to its size (8 at
    // most) from the stream origin; XCDR2 caps that at 4, and a struct opens
    // with a 4-byte DHEADER holding its body length.
    extern crate std;

    use super::*;
    use nros_serdes::EncodingVersion;
    use std::{vec, vec::Vec};

    #[derive(Clone, Copy, Debug)]
    enum F {
        Bool(bool),
        I8(i8),
        U8(u8),
        I16(i16),
        I32(i32),
        F32(f32),
        I64(i64),
        F64(f64),
        Str(&'static str),
    }

    impl F {
        fn bytes(self) -> (usize, Vec<u8>) {
            match self {
                F::Bool(v) => (1, vec![v as u8]),
                F::I8(v) => (1, v.to_le_bytes().to_vec()),
                F::U8(v) => (1, vec![v]),
                F::I16(v) => (2, v.to_le_bytes().to_vec()),
                F::I32(v) => (4, v.to_le_bytes().to_vec()),
                F::F32(v) => (4, v.to_le_bytes().to_vec()),
                F::I64(v) => (8, v.to_le_bytes().to_vec()),
                F::F64(v) => (8, v.to_le_bytes().to_vec()),
                F::Str(_) => unreachable!("strings are laid out by `put`"),
            }
        }
    }

    /// The result type of one case: a struct of `fields`, serialized the way
    /// generated code does (its own DHEADER under XCDR2).
    struct Shape(&'static [F]);

    impl Serialize for Shape {
        fn serialize(&self, w: &mut CdrWriter) -> Result<(), SerError> {
            let mark = w.begin_dheader()?;
            for f in self.0 {
                match *f {
                    F::Bool(v) => w.write_bool(v)?,
                    F::I8(v) => w.write_i8(v)?,
                    F::U8(v) => w.write_u8(v)?,
                    F::I16(v) => w.write_i16(v)?,
                    F::I32(v) => w.write_i32(v)?,
                    F::F32(v) => w.write_f32(v)?,
                    F::I64(v) => w.write_i64(v)?,
                    F::F64(v) => w.write_f64(v)?,
                    F::Str(v) => w.write_string(v)?,
                }
            }
            w.end_dheader(mark)
        }
    }

    impl Deserialize for Shape {
        fn deserialize(r: &mut CdrReader) -> Result<Self, DeserError> {
            // Reads nothing back: the round trip below compares bytes.
            let _ = r;
            Ok(Shape(&[]))
        }
    }

    /// The oracle: the stream after the 4-byte encapsulation header.
    struct Oracle {
        out: Vec<u8>,
        max_align: usize,
    }

    impl Oracle {
        fn align(&mut self, n: usize) {
            let a = n.min(self.max_align);
            while !self.out.len().is_multiple_of(a) {
                self.out.push(0);
            }
        }
        fn put(&mut self, f: F) {
            if let F::Str(s) = f {
                self.align(4);
                self.out
                    .extend_from_slice(&((s.len() + 1) as u32).to_le_bytes());
                self.out.extend_from_slice(s.as_bytes());
                self.out.push(0);
                return;
            }
            let (size, bytes) = f.bytes();
            self.align(size);
            self.out.extend_from_slice(&bytes);
        }
        /// A DHEADER under XCDR2: reserve 4 bytes, return where.
        fn open(&mut self, xcdr2: bool) -> Option<usize> {
            xcdr2.then(|| {
                self.align(4);
                self.out.extend_from_slice(&[0; 4]);
                self.out.len()
            })
        }
        fn close(&mut self, at: Option<usize>) {
            if let Some(body) = at {
                let len = (self.out.len() - body) as u32;
                self.out[body - 4..body].copy_from_slice(&len.to_le_bytes());
            }
        }
    }

    fn oracle(xcdr2: bool, status: i8, fields: &[F]) -> Vec<u8> {
        let mut o = Oracle {
            out: Vec::new(),
            max_align: if xcdr2 { 4 } else { 8 },
        };
        let outer = o.open(xcdr2);
        o.put(F::I8(status));
        let inner = o.open(xcdr2);
        for f in fields {
            o.put(*f);
        }
        o.close(inner);
        o.close(outer);
        let mut v = vec![0x00, if xcdr2 { 0x09 } else { 0x01 }, 0x00, 0x00];
        v.extend_from_slice(&o.out);
        v
    }

    const CASES: &[&[F]] = &[
        &[F::Bool(true), F::I32(0x0a0b_0c0d)],
        &[F::I32(0x0102_0304), F::F64(1.5)],
        &[F::F64(-2.25)],
        &[F::I64(i64::MIN), F::Bool(false)],
        &[F::I8(-7)],
        &[F::U8(3), F::U8(4), F::I64(0x1122_3344_5566_7788)],
        &[F::I16(-300), F::F32(0.5), F::F64(9.0)],
        &[F::Bool(true), F::F64(2.0), F::Bool(false), F::I64(5)],
        &[F::Str("done"), F::F64(3.0)],
        &[F::Bool(true), F::Str("x"), F::I16(1)],
        &[],
    ];

    #[test]
    fn a_get_result_response_is_one_stream_for_every_shape_and_encoding() {
        for xcdr2 in [false, true] {
            for (n, fields) in CASES.iter().enumerate() {
                for status in [0i8, 4, 5, 6] {
                    let mut buf = [0u8; 256];
                    let mut w = if xcdr2 {
                        CdrWriter::new_with_header_xcdr2(&mut buf).unwrap()
                    } else {
                        CdrWriter::new_with_header(&mut buf).unwrap()
                    };
                    encode_get_result_response(&mut w, status, &Shape(fields)).unwrap();
                    let len = w.position();
                    let want = oracle(xcdr2, status, fields);
                    assert_eq!(
                        &buf[..len],
                        &want[..],
                        "case {n} {fields:?}, xcdr2 = {xcdr2}, status {status}"
                    );

                    // The status reads back where the representation puts it,
                    // and can be set there without touching the result.
                    assert_eq!(get_result_status(&buf[..len]), Ok(status));
                    set_get_result_status(&mut buf[..len], 6).unwrap();
                    let mut moved = want.clone();
                    moved[if xcdr2 { 8 } else { 4 }] = 6;
                    assert_eq!(&buf[..len], &moved[..], "case {n}: only the status moved");

                    let r = CdrReader::new_with_header(&buf[..len]).unwrap();
                    assert_eq!(
                        r.version(),
                        if xcdr2 {
                            EncodingVersion::Xcdr2
                        } else {
                            EncodingVersion::Xcdr1
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn a_decoded_response_yields_its_status_and_result() {
        struct P(bool, f64);
        impl Serialize for P {
            fn serialize(&self, w: &mut CdrWriter) -> Result<(), SerError> {
                let m = w.begin_dheader()?;
                w.write_bool(self.0)?;
                w.write_f64(self.1)?;
                w.end_dheader(m)
            }
        }
        impl Deserialize for P {
            fn deserialize(r: &mut CdrReader) -> Result<Self, DeserError> {
                let s = r.begin_dheader()?;
                let v = P(r.read_bool()?, r.read_f64()?);
                r.end_dheader(s)?;
                Ok(v)
            }
        }
        for xcdr2 in [false, true] {
            let mut buf = [0u8; 64];
            let mut w = if xcdr2 {
                CdrWriter::new_with_header_xcdr2(&mut buf).unwrap()
            } else {
                CdrWriter::new_with_header(&mut buf).unwrap()
            };
            encode_get_result_response(&mut w, 4, &P(true, 1.25)).unwrap();
            let len = w.position();
            let mut r = CdrReader::new_with_header(&buf[..len]).unwrap();
            let (status, p) = decode_get_result_response::<P>(&mut r).unwrap();
            assert_eq!((status, p.0, p.1), (4, true, 1.25), "xcdr2 = {xcdr2}");
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::format;

    #[test]
    fn test_goal_status_is_terminal() {
        assert!(!GoalStatusCode::Unknown.is_terminal());
        assert!(!GoalStatusCode::Accepted.is_terminal());
        assert!(!GoalStatusCode::Executing.is_terminal());
        assert!(!GoalStatusCode::Canceling.is_terminal());
        assert!(GoalStatusCode::Succeeded.is_terminal());
        assert!(GoalStatusCode::Canceled.is_terminal());
        assert!(GoalStatusCode::Aborted.is_terminal());
    }

    #[test]
    fn test_goal_status_is_active() {
        assert!(!GoalStatusCode::Unknown.is_active());
        assert!(GoalStatusCode::Accepted.is_active());
        assert!(GoalStatusCode::Executing.is_active());
        assert!(GoalStatusCode::Canceling.is_active());
        assert!(!GoalStatusCode::Succeeded.is_active());
        assert!(!GoalStatusCode::Canceled.is_active());
        assert!(!GoalStatusCode::Aborted.is_active());
    }

    #[test]
    fn test_goal_status_from_i8() {
        assert_eq!(GoalStatusCode::from_i8(0), Some(GoalStatusCode::Unknown));
        assert_eq!(GoalStatusCode::from_i8(1), Some(GoalStatusCode::Accepted));
        assert_eq!(GoalStatusCode::from_i8(2), Some(GoalStatusCode::Executing));
        assert_eq!(GoalStatusCode::from_i8(3), Some(GoalStatusCode::Canceling));
        assert_eq!(GoalStatusCode::from_i8(4), Some(GoalStatusCode::Succeeded));
        assert_eq!(GoalStatusCode::from_i8(5), Some(GoalStatusCode::Canceled));
        assert_eq!(GoalStatusCode::from_i8(6), Some(GoalStatusCode::Aborted));
        assert_eq!(GoalStatusCode::from_i8(7), None);
        assert_eq!(GoalStatusCode::from_i8(-1), None);
    }

    #[test]
    fn test_goal_id_zero() {
        let id = GoalUuid::zero();
        assert!(id.is_zero());
        assert_eq!(id.uuid, [0; 16]);
    }

    #[test]
    fn test_goal_id_from_counter() {
        let id1 = GoalUuid::from_counter(1);
        let id2 = GoalUuid::from_counter(2);

        assert!(!id1.is_zero());
        assert!(!id2.is_zero());
        assert_ne!(id1, id2);

        // Same counter should produce same ID
        let id1_again = GoalUuid::from_counter(1);
        assert_eq!(id1, id1_again);
    }

    #[test]
    fn test_goal_id_display() {
        let id = GoalUuid::new([
            0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
            0x77, 0x88,
        ]);
        let s = format!("{}", id);
        assert_eq!(s, "12345678-9abc-def0-1122-334455667788");
    }

    #[test]
    fn test_cancel_return_code_from_i8() {
        assert_eq!(CancelResponseCode::from_i8(0), Some(CancelResponseCode::Ok));
        assert_eq!(
            CancelResponseCode::from_i8(1),
            Some(CancelResponseCode::Rejected)
        );
        assert_eq!(
            CancelResponseCode::from_i8(2),
            Some(CancelResponseCode::UnknownGoal)
        );
        assert_eq!(
            CancelResponseCode::from_i8(3),
            Some(CancelResponseCode::GoalTerminated)
        );
        assert_eq!(CancelResponseCode::from_i8(4), None);
    }

    /// Issue 0796 — the per-goal decision and the RPC return code are two
    /// types now, and the thing that made the collision dangerous is that
    /// their discriminants OVERLAP with opposite meanings: 0 is "reject this
    /// goal" on one and "the RPC succeeded" on the other. A cast between them
    /// is therefore never a no-op, which is what this pins down.
    #[test]
    fn test_cancel_response_is_not_a_return_code() {
        assert_eq!(CancelResponse::from_i8(0), Some(CancelResponse::Reject));
        assert_eq!(CancelResponse::from_i8(1), Some(CancelResponse::Accept));
        assert_eq!(CancelResponse::from_i8(2), None);
        assert_eq!(CancelResponse::default(), CancelResponse::Reject);

        // Same byte, opposite verdicts.
        assert_eq!(CancelResponse::Reject as i8, CancelResponseCode::Ok as i8);
        assert_eq!(
            CancelResponse::Accept as i8,
            CancelResponseCode::Rejected as i8
        );
    }

    #[test]
    fn test_goal_response_is_accepted() {
        assert!(!GoalResponse::Reject.is_accepted());
        assert!(GoalResponse::AcceptAndExecute.is_accepted());
        assert!(GoalResponse::AcceptAndDefer.is_accepted());
    }

    #[test]
    fn test_goal_info_new() {
        let goal_id = GoalUuid::from_counter(42);
        let info = GoalInfo::new(goal_id, 123, 456);
        assert_eq!(info.goal_id, goal_id);
        assert_eq!(info.stamp_sec, 123);
        assert_eq!(info.stamp_nanosec, 456);
    }

    #[test]
    fn test_goal_info_with_id() {
        let goal_id = GoalUuid::from_counter(42);
        let info = GoalInfo::with_id(goal_id);
        assert_eq!(info.goal_id, goal_id);
        assert_eq!(info.stamp_sec, 0);
        assert_eq!(info.stamp_nanosec, 0);
    }

    #[test]
    fn test_goal_status_stamped() {
        let goal_id = GoalUuid::from_counter(1);
        let info = GoalInfo::with_id(goal_id);
        let stamped = GoalStatusStamped::new(info, GoalStatusCode::Executing);
        assert_eq!(stamped.goal_info.goal_id, goal_id);
        assert_eq!(stamped.status, GoalStatusCode::Executing);
    }

    #[test]
    fn test_goal_id_serialization() {
        use nros_serdes::{CdrReader, CdrWriter};

        let original = GoalUuid::new([
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
            0x0f, 0x10,
        ]);

        // Serialize
        let mut buf = [0u8; 32];
        let mut writer = CdrWriter::new(&mut buf);
        original.serialize(&mut writer).unwrap();
        let len = writer.position();
        assert_eq!(len, 16); // UUID is 16 bytes

        // Deserialize
        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = GoalUuid::deserialize(&mut reader).unwrap();

        assert_eq!(original, deserialized);
    }

    #[test]
    fn test_goal_status_serialization() {
        use nros_serdes::{CdrReader, CdrWriter};

        for status in [
            GoalStatusCode::Unknown,
            GoalStatusCode::Accepted,
            GoalStatusCode::Executing,
            GoalStatusCode::Canceling,
            GoalStatusCode::Succeeded,
            GoalStatusCode::Canceled,
            GoalStatusCode::Aborted,
        ] {
            let mut buf = [0u8; 8];
            let len = {
                let mut writer = CdrWriter::new(&mut buf);
                status.serialize(&mut writer).unwrap();
                writer.position()
            };

            let mut reader = CdrReader::new(&buf[..len]);
            let deserialized = GoalStatusCode::deserialize(&mut reader).unwrap();

            assert_eq!(status, deserialized);
        }
    }

    #[test]
    fn test_goal_info_serialization() {
        use nros_serdes::{CdrReader, CdrWriter};

        let goal_id = GoalUuid::from_counter(42);
        let original = GoalInfo::new(goal_id, 1234567890, 123456789);

        // Serialize
        let mut buf = [0u8; 64];
        let mut writer = CdrWriter::new(&mut buf);
        original.serialize(&mut writer).unwrap();
        let len = writer.position();
        // UUID (16) + i32 (4) + u32 (4) = 24 bytes
        assert_eq!(len, 24);

        // Deserialize
        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = GoalInfo::deserialize(&mut reader).unwrap();

        assert_eq!(original.goal_id, deserialized.goal_id);
        assert_eq!(original.stamp_sec, deserialized.stamp_sec);
        assert_eq!(original.stamp_nanosec, deserialized.stamp_nanosec);
    }

    #[test]
    fn test_goal_status_stamped_serialization() {
        use nros_serdes::{CdrReader, CdrWriter};

        let goal_id = GoalUuid::from_counter(99);
        let goal_info = GoalInfo::new(goal_id, 987654321, 111222333);
        let original = GoalStatusStamped::new(goal_info, GoalStatusCode::Succeeded);

        // Serialize
        let mut buf = [0u8; 64];
        let mut writer = CdrWriter::new(&mut buf);
        original.serialize(&mut writer).unwrap();
        let len = writer.position();
        // GoalInfo (24) + i8 (1) = 25 bytes
        assert_eq!(len, 25);

        // Deserialize
        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = GoalStatusStamped::deserialize(&mut reader).unwrap();

        assert_eq!(original.goal_info.goal_id, deserialized.goal_info.goal_id);
        assert_eq!(
            original.goal_info.stamp_sec,
            deserialized.goal_info.stamp_sec
        );
        assert_eq!(
            original.goal_info.stamp_nanosec,
            deserialized.goal_info.stamp_nanosec
        );
        assert_eq!(original.status, deserialized.status);
    }
}

// =============================================================================
// Kani bounded model checking proofs
// =============================================================================

#[cfg(kani)]
mod verification {
    use super::*;

    // ---- GoalStatusCode ----

    #[kani::proof]
    fn goal_status_from_i8_valid_range() {
        let val: i8 = kani::any();
        let status = GoalStatusCode::from_i8(val);
        if (0..=6).contains(&val) {
            assert!(status.is_some());
        } else {
            assert!(status.is_none());
        }
    }

    #[kani::proof]
    fn goal_status_terminal_active_exclusive() {
        let val: i8 = kani::any();
        kani::assume((0..=6).contains(&val));
        let status = GoalStatusCode::from_i8(val).unwrap();
        // Terminal and active must be mutually exclusive
        assert!(!(status.is_terminal() && status.is_active()));
        // Unknown(0) is neither terminal nor active
        if val == 0 {
            assert!(!status.is_terminal());
            assert!(!status.is_active());
        }
        // Active: 1, 2, 3
        if (1..=3).contains(&val) {
            assert!(status.is_active());
            assert!(!status.is_terminal());
        }
        // Terminal: 4, 5, 6
        if (4..=6).contains(&val) {
            assert!(status.is_terminal());
            assert!(!status.is_active());
        }
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn goal_status_serialize_roundtrip() {
        let val: i8 = kani::any();
        kani::assume((0..=6).contains(&val));
        let status = GoalStatusCode::from_i8(val).unwrap();

        let mut buf = [0u8; 8];
        let len = {
            let mut writer = CdrWriter::new(&mut buf);
            status.serialize(&mut writer).unwrap();
            writer.position()
        };

        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = GoalStatusCode::deserialize(&mut reader).unwrap();
        assert_eq!(status, deserialized);
    }

    // ---- GoalResponse ----

    #[kani::proof]
    fn goal_response_from_i8_valid_range() {
        let val: i8 = kani::any();
        let resp = GoalResponse::from_i8(val);
        if (0..=2).contains(&val) {
            assert!(resp.is_some());
        } else {
            assert!(resp.is_none());
        }
    }

    #[kani::proof]
    fn goal_response_is_accepted_consistent() {
        let val: i8 = kani::any();
        kani::assume((0..=2).contains(&val));
        let resp = GoalResponse::from_i8(val).unwrap();
        // Reject(0) → not accepted; AcceptAndExecute(1), AcceptAndDefer(2) → accepted
        assert_eq!(resp.is_accepted(), val >= 1);
    }

    // ---- CancelResponseCode ----

    #[kani::proof]
    fn cancel_return_code_from_i8_valid_range() {
        let val: i8 = kani::any();
        let resp = CancelResponseCode::from_i8(val);
        if (0..=3).contains(&val) {
            assert!(resp.is_some());
        } else {
            assert!(resp.is_none());
        }
    }

    // ---- CancelResponse ----

    #[kani::proof]
    fn cancel_response_from_i8_valid_range() {
        let val: i8 = kani::any();
        let resp = CancelResponse::from_i8(val);
        if (0..=1).contains(&val) {
            assert!(resp.is_some());
        } else {
            assert!(resp.is_none());
        }
    }

    // ---- GoalUuid ----

    #[kani::proof]
    fn goal_id_zero_is_zero() {
        let id = GoalUuid::zero();
        assert!(id.is_zero());
    }

    #[kani::proof]
    fn goal_id_from_counter_deterministic() {
        let counter: u64 = kani::any();
        // Constrain for CBMC tractability (exercises same byte/bit logic)
        kani::assume(counter <= 1_000_000);
        let id1 = GoalUuid::from_counter(counter);
        let id2 = GoalUuid::from_counter(counter);
        assert_eq!(id1, id2);
    }

    #[kani::proof]
    fn goal_id_from_counter_not_zero() {
        let counter: u64 = kani::any();
        kani::assume(counter > 0 && counter <= 1_000_000);
        let id = GoalUuid::from_counter(counter);
        assert!(!id.is_zero());
    }

    #[kani::proof]
    #[kani::unwind(20)]
    fn goal_id_serialize_roundtrip() {
        let mut uuid = [0u8; 16];
        // Use a few arbitrary bytes (bounded for tractability)
        uuid[0] = kani::any();
        uuid[7] = kani::any();
        uuid[15] = kani::any();
        let id = GoalUuid::new(uuid);

        let mut buf = [0u8; 32];
        let len = {
            let mut writer = CdrWriter::new(&mut buf);
            id.serialize(&mut writer).unwrap();
            writer.position()
        };

        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = GoalUuid::deserialize(&mut reader).unwrap();
        assert_eq!(id, deserialized);
    }
}
