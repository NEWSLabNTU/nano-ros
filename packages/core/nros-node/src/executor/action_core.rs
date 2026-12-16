//! Type-agnostic action protocol core types.
//!
//! [`ActionServerCore`] and [`ActionClientCore`] handle the raw-bytes
//! action protocol (GoalUuid framing, status publishing, result slab)
//! without requiring `RosAction` type parameters. The typed
//! [`ActionServer`](super::handles::ActionServer) and
//! [`ActionClient`](super::handles::ActionClient) wrap these cores
//! and add serialization/deserialization at the boundary.

use nros_core::{
    CdrReader, CdrWriter, GoalInfo, GoalStatusCode, GoalStatusStamped, GoalUuid, Serialize, Time,
};
use nros_rmw::{ClientTrait, Publisher, ServiceTrait, Subscription, TransportError};

use super::types::NodeError;
use crate::session;

/// Scratch buffer for a decoded CancelGoal request. Cancel payloads are
/// tiny (a `GoalUuid` + a `builtin_interfaces/Time` stamp), so a fixed
/// 256-byte buffer covers them without a const-generic parameter like the
/// goal/result/feedback slabs.
pub(crate) const CANCEL_BUF: usize = 256;

/// DDS type name of an action's `send_goal` / `get_result` service.
///
/// ROS 2 names the action's two services by their per-channel service types —
/// `<Action>_SendGoal` / `<Action>_GetResult` — **not** the bare action type
/// (`<Action>`). A real `rcl_action` peer matches on those, so advertising the
/// bare action type leaves our send_goal/get_result services undiscovered and
/// every goal times out.
///
/// The codegen emits each channel's *request* envelope type name in DDS form,
/// e.g. `example_interfaces::action::dds_::Fibonacci_SendGoal_Request_`. The
/// service layer (`xrce_dds_request_type` / the Zenoh shim) extends a base type
/// ending in `_` with `Request_` / `Response_`, so the base we must pass is the
/// request type name with its trailing `Request_` stripped:
/// `…Fibonacci_SendGoal_Request_` → `…Fibonacci_SendGoal_`. Falls back to the
/// bare action type if the request name has an unexpected shape.
pub(crate) fn action_service_base_type<'a>(
    request_type_name: &'a str,
    fallback_action_type: &'a str,
) -> &'a str {
    request_type_name
        .strip_suffix("Request_")
        .unwrap_or(fallback_action_type)
}

/// The per-channel DDS type name for a RAW-registered action server.
///
/// The typed path derives these from `A::SendGoalRequest::TYPE_NAME` via
/// `action_service_base_type`. The raw path (`register_action_server_raw*`)
/// has only the BARE action type, so it must construct them — and until
/// a fix it did not, advertising `…Fibonacci_` on send_goal / get_result
/// / feedback where ROS 2 expects `…Fibonacci_SendGoal_`,
/// `…Fibonacci_GetResult_` and `…Fibonacci_FeedbackMessage_`. The type name is
/// baked into the keyexpr, so a client's query never matched the server's
/// queryable and every goal timed out with `Transport(Timeout)` — exactly the
/// failure `action_service_base_type`'s own doc warns about, on the other
/// registration path.
///
/// `action_type` is DDS-form and ends in `_` (`…::dds_::Fibonacci_`); the
/// result replaces that suffix with `_<Channel>_`. Returns the bare type
/// unchanged if it has an unexpected shape, matching the typed path's
/// fallback.
pub fn action_channel_type<const N: usize>(
    action_type: &str,
    channel: &str,
) -> heapless::String<N> {
    let mut out: heapless::String<N> = heapless::String::new();
    let base = action_type.strip_suffix('_').unwrap_or(action_type);
    if out.push_str(base).is_err()
        || out.push('_').is_err()
        || out.push_str(channel).is_err()
        || out.push('_').is_err()
    {
        let mut fallback: heapless::String<N> = heapless::String::new();
        let _ = fallback.push_str(action_type);
        return fallback;
    }
    out
}

/// Scratch buffer for serializing a `GoalStatusArray` before publishing it
/// on the status topic. It is a local in
/// [`publish_status_array`](crate::executor::ffi::ActionServerCoreFfi::publish_status_array), so it is
/// stack, not static — which is why it is not simply made large enough for any
/// `MAX_GOALS` anyone might pick. What it must hold is stated exactly by
/// [`status_array_bytes`] and checked at COMPILE time per instantiation; see
/// [`ActionServerCore::STATUS_ARRAY_FITS`].
pub(crate) const STATUS_ARRAY_BUF: usize = 512;

/// Bytes one `GoalStatusStamped` occupies when another entry follows it.
///
/// `GoalInfo` is a fixed `uint8[16]` (16 unaligned bytes) + `int32 sec` +
/// `uint32 nanosec`, then `int8 status` — 25 bytes — and the NEXT entry's `sec`
/// forces a 4-byte alignment pad, so the stride is 28. MEASURED against the
/// real `CdrWriter` by `status_array_entry_layout_is_measured`, not
/// asserted from this comment: the const and the serializer have to agree or
/// the compile-time bound below is checking the wrong number.
pub(crate) const STATUS_ENTRY_STRIDE: usize = 28;

/// The LAST entry carries no trailing alignment pad, so it is 3 bytes shorter
/// than [`STATUS_ENTRY_STRIDE`].
pub(crate) const STATUS_ENTRY_TAIL: usize = 25;

/// CDR encapsulation header (4) + the sequence length prefix (4).
pub(crate) const STATUS_ARRAY_PREAMBLE: usize = 8;

/// Exact serialized size of a `GoalStatusArray` carrying `entries` entries.
pub(crate) const fn status_array_bytes(entries: usize) -> usize {
    if entries == 0 {
        STATUS_ARRAY_PREAMBLE
    } else {
        STATUS_ARRAY_PREAMBLE + STATUS_ENTRY_STRIDE * (entries - 1) + STATUS_ENTRY_TAIL
    }
}

// ============================================================================
// Supporting types
// ============================================================================

/// Goal tracked by the core — GoalUuid, status and acceptance stamp; no typed data.
#[derive(Clone, Copy)]
pub struct RawActiveGoal {
    /// Goal ID.
    pub goal_id: GoalUuid,
    /// Current status.
    pub status: GoalStatusCode,
    /// When the server ACCEPTED the goal, on the ROS clock
    /// (`Clock::ros_time()`: `/clock` when a source drives it, the port's wall
    /// clock otherwise — rcl_action stamps with the server's clock the same
    /// way). A `CancelGoal` request with a stamp cancels the goals accepted at
    /// or before it, and every `GoalInfo` this server writes carries it. A
    /// board with no wall clock stamps zero, so a stamped cancel there selects
    /// every goal.
    pub stamp: Time,
}

/// A `get_result` request held until its goal terminates.
///
/// `sequence_number` is the service-backend reply-correlation token; the backend
/// must be able to `send_response(sequence_number, …)` after the handler returned
/// (Cyclone native; XRCE/Zenoh via seq-keyed reply tables).
#[derive(Clone, Copy)]
pub struct PendingGetResult {
    /// Goal whose terminal result the requester is waiting for.
    pub goal_id: GoalUuid,
    /// Backend reply-correlation token for the deferred `send_response`.
    pub sequence_number: i64,
}

/// Completed goal result metadata — indexes into the result slab.
///
/// Entries are kept in **completion order**, which is also **increasing
/// `offset` order**: results are appended at `result_slab_used` and the slab is
/// compacted in place whenever an entry is reclaimed. Every reclamation path
/// preserves that ordering (`heapless::Vec::remove` / `retain`, never
/// `swap_remove`) because `ActionServerCore::compact_result_slab` moves
/// survivors *down* and would clobber a not-yet-moved entry otherwise.
#[derive(Clone, Copy)]
pub struct CompletedResultEntry {
    /// Unique identifier for the completed goal.
    pub goal_id: GoalUuid,
    /// Terminal status of the goal.
    pub status: GoalStatusCode,
    /// Byte offset into the result slab.
    pub offset: usize,
    /// Length of the serialised result in bytes.
    pub len: usize,
    /// `true` once a `get_result` reply carrying this result has been sent —
    /// either the deferred flush in
    /// [`ActionServerCore::complete_goal_raw`](crate::executor::ffi::ActionServerCoreFfi::complete_goal_raw) or the immediate reply in
    /// [`ActionServerCore::try_handle_get_result_raw`](crate::executor::ffi::ActionServerCoreFfi::try_handle_get_result_raw).
    ///
    /// This is the reclamation priority. A delivered result has
    /// served its purpose (rcl would let its `result_timeout` retire it), so it
    /// is evicted before any result nobody has fetched yet.
    pub delivered: bool,
}

/// One goal a `CancelGoal` request selected: what its handler is asked
/// about, copied out of `active_goals` (see
/// [`ActionServerCore::recv_cancel`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CancelRow {
    pub(crate) goal_id: GoalUuid,
    pub(crate) status: GoalStatusCode,
    stamp: Time,
}

/// A received `CancelGoal` request, selected but not yet answered: the
/// handle between [`ActionServerCore::recv_cancel`] and
/// [`ActionServerCore::reply_cancel`].
pub(crate) struct CancelSelection<const MAX_GOALS: usize> {
    /// The goal id the request named (zero for the cancel-all forms).
    pub(crate) goal_id: GoalUuid,
    sequence_number: i64,
    early: Option<nros_core::CancelResponseCode>,
    /// Selected goals, in `active_goals` order at selection time.
    pub(crate) rows: [Option<CancelRow>; MAX_GOALS],
}

/// Information about a peeked cancel-goal
/// request. Returned by
/// [`ActionServerCore::try_recv_cancel_request`](crate::executor::ffi::ActionServerCoreFfi::try_recv_cancel_request).
pub struct PendingCancelRequest {
    /// The goal_id named in the cancel request.
    pub goal_id: GoalUuid,
    /// Service sequence number — pass back to
    /// [`ActionServerCore::send_cancel_reply`](crate::executor::ffi::ActionServerCoreFfi::send_cancel_reply).
    pub sequence_number: i64,
    /// Snapshot of the goal's current status at peek time
    /// (`GoalStatusCode::Unknown` if no matching active goal).
    pub current_status: GoalStatusCode,
}

/// Information about a received goal request.
pub struct RawGoalRequest {
    /// The parsed goal ID.
    pub goal_id: GoalUuid,
    /// Sequence number for the service reply.
    pub sequence_number: i64,
    /// Offset into the goal buffer where the CDR payload begins.
    /// Backends may prepend a sequence-number header (DDS) or place
    /// the payload at offset 0 (zenoh).
    pub data_offset: usize,
    /// Length of valid CDR data starting at `data_offset`.
    pub data_len: usize,
}

// ============================================================================
// GoalUuid CDR helpers
// ============================================================================

/// Read a GoalUuid from a CDR reader as a fixed `uint8[16]` array.
///
/// ROS 2 actions carry the goal id as `unique_identifier_msgs/UUID`, whose
/// single field is a **fixed-size** `uint8[16]` array — CDR fixed arrays have
/// **no** length prefix. We must read exactly 16 bytes with no leading count,
/// matching `unique_identifier_msgs::msg::UUID::deserialize`. (The pre-233.6
/// framing wrote a `u32(16)` sequence prefix, which self-matched nano-ros peers
/// but added 4 bytes a real `rcl_action` peer rejects.)
fn read_goal_id(reader: &mut CdrReader<'_>) -> Result<GoalUuid, NodeError> {
    let mut goal_id = GoalUuid::default();
    for byte in &mut goal_id.uuid {
        *byte = reader
            .read_u8()
            .map_err(|_| NodeError::Transport(TransportError::DeserializationError))?;
    }
    Ok(goal_id)
}

/// Write a GoalUuid into a CDR writer as a fixed `uint8[16]` array (no length
/// prefix) — see [`read_goal_id`] for why the prefix must be absent.
fn write_goal_id(writer: &mut CdrWriter<'_>, goal_id: &GoalUuid) -> Result<(), NodeError> {
    for b in &goal_id.uuid {
        writer.write_u8(*b).map_err(|_| NodeError::Serialization)?;
    }
    Ok(())
}

// ============================================================================
// ActionServerCore
// ============================================================================

/// Type-agnostic action server core handling the raw-bytes protocol.
///
/// Manages active goal tracking (GoalUuid + status), completed result storage
/// in a fixed-size slab, and all CDR framing for the action protocol.
///
/// The typed [`ActionServer`](super::handles::ActionServer) wraps this
/// and adds `A::Goal` / `A::Feedback` / `A::Result` (de)serialization.
pub struct ActionServerCore<
    const GOAL_BUF: usize = { crate::config::DEFAULT_RX_BUF_SIZE },
    const RESULT_BUF: usize = { crate::config::DEFAULT_RX_BUF_SIZE },
    const FEEDBACK_BUF: usize = { crate::config::DEFAULT_RX_BUF_SIZE },
    const MAX_GOALS: usize = 4,
> {
    pub(crate) send_goal_server: session::RmwServiceServer,
    pub(crate) cancel_goal_server: session::RmwServiceServer,
    pub(crate) get_result_server: session::RmwServiceServer,
    pub(crate) feedback_publisher: session::RmwPublisher,
    pub(crate) status_publisher: session::RmwPublisher,
    pub(crate) active_goals: heapless::Vec<RawActiveGoal, MAX_GOALS>,
    pub(crate) completed_results: heapless::Vec<CompletedResultEntry, MAX_GOALS>,
    /// `get_result` requests that arrived while their goal was still active
    /// (Phase 237). `rclcpp_action` sends `get_result` immediately after
    /// acceptance and expects the reply only once the goal terminates, so we
    /// hold the request's correlation token (`sequence_number`) here and flush
    /// it in [`Self::complete_goal_raw`]. Deferral relies on the service
    /// backend honoring `send_response(seq)` after the handler returns — the
    /// seq-keyed reply contract (Cyclone native; XRCE/Zenoh per Phase 237).
    pub(crate) pending_get_results: heapless::Vec<PendingGetResult, MAX_GOALS>,
    /// Slab storage for completed result CDR bytes.
    ///
    /// A bump region whose survivors are compacted on reclamation — see
    /// [`CompletedResultEntry`] and
    /// [`reserve_result_space`](Self::reserve_result_space).
    pub(crate) result_slab: [u8; RESULT_BUF],
    /// Bytes of [`result_slab`](Self::result_slab) currently held by the
    /// entries in `completed_results`. Compaction keeps the live bytes in
    /// `[0, result_slab_used)` with no holes, so this is exactly the sum of the
    /// entries' `len`.
    pub(crate) result_slab_used: usize,
    pub(crate) goal_buffer: [u8; GOAL_BUF],
    pub(crate) feedback_buffer: [u8; FEEDBACK_BUF],
    pub(crate) cancel_buffer: [u8; CANCEL_BUF],
}

impl<
    const GOAL_BUF: usize,
    const RESULT_BUF: usize,
    const FEEDBACK_BUF: usize,
    const MAX_GOALS: usize,
> ActionServerCore<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>
{
    // GitHub #6832.
    /// Wake `waker` on a request to any of the three services. `true` only
    /// when every one of them can: a server one service of which cannot is
    /// asked every pass, as before.
    pub(crate) fn register_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ServiceTrait as _;
        // Every one is asked: `&&` would leave the later ones unarmed.
        self.send_goal_server.register_waker(waker)
            & self.cancel_goal_server.register_waker(waker)
            & self.get_result_server.register_waker(waker)
    }

    /// Issue 2360 — build a core IN PLACE at `dst`, never on the stack.
    ///
    /// The core holds every buffer the server uses (goal, result, feedback,
    /// cancel: 3 KiB plus 256 B at the default sizes, plus the pending-goal
    /// vectors), and building it as a value then moving it into the arena kept
    /// those bytes on the registering thread's stack: 15,916 B of frame on a
    /// Rust Zephyr action server, whose 32 KiB main stack overflowed. Each
    /// field is written through its own pointer, the buffers by `write_bytes`.
    ///
    /// This writes the core's STATE: its goal tables and buffers. Its five
    /// endpoint handles are created and written one at a time by
    /// `Executor::put_action_server_endpoint` (#6561), so no two of them
    /// are ever in one frame.
    ///
    /// # Safety
    ///
    /// `dst` must be valid for writes of `Self` and properly aligned. The core
    /// is fully initialised only once the endpoint writer has written all five
    /// handles too; until then it must not be read, dropped or referenced as a
    /// whole. [`Self::_every_field_is_written`] makes a field added later a
    /// compile error until one of the two writers covers it.
    pub(crate) unsafe fn init_state_in_place(dst: *mut Self) {
        use core::ptr::addr_of_mut;
        // SAFETY: the caller's contract — `dst` is valid and aligned, so each
        // field projection is too; every write targets a distinct field, and
        // none reads or drops the uninitialised destination.
        unsafe {
            addr_of_mut!((*dst).active_goals).write(heapless::Vec::new());
            addr_of_mut!((*dst).completed_results).write(heapless::Vec::new());
            addr_of_mut!((*dst).pending_get_results).write(heapless::Vec::new());
            addr_of_mut!((*dst).result_slab).write_bytes(0, 1);
            addr_of_mut!((*dst).result_slab_used).write(0);
            addr_of_mut!((*dst).goal_buffer).write_bytes(0, 1);
            addr_of_mut!((*dst).feedback_buffer).write_bytes(0, 1);
            addr_of_mut!((*dst).cancel_buffer).write_bytes(0, 1);
        }
    }

    /// Never called: names every field with no `..`, so adding one to the
    /// struct fails to compile until it is written in place too: by
    /// [`Self::init_state_in_place`], or, for an endpoint handle, by
    /// `Executor::put_action_server_endpoint`.
    #[allow(dead_code)]
    fn _every_field_is_written(&self) {
        let Self {
            send_goal_server: _,
            cancel_goal_server: _,
            get_result_server: _,
            feedback_publisher: _,
            status_publisher: _,
            active_goals: _,
            completed_results: _,
            pending_get_results: _,
            result_slab: _,
            result_slab_used: _,
            goal_buffer: _,
            feedback_buffer: _,
            cancel_buffer: _,
        } = self;
    }

    /// Phase 122.3.c.6.b — construct an `ActionServerCore` from the
    /// 5 already-built transport channels. Caller (typically the C
    /// API's `rclc_polling_action_server_init`) owns wiring the
    /// channels via the session's `create_*` methods.
    pub(crate) fn from_channels(
        send_goal_server: session::RmwServiceServer,
        cancel_goal_server: session::RmwServiceServer,
        get_result_server: session::RmwServiceServer,
        feedback_publisher: session::RmwPublisher,
        status_publisher: session::RmwPublisher,
    ) -> Self {
        Self {
            send_goal_server,
            cancel_goal_server,
            get_result_server,
            feedback_publisher,
            status_publisher,
            active_goals: heapless::Vec::new(),
            completed_results: heapless::Vec::new(),
            pending_get_results: heapless::Vec::new(),
            result_slab: [0u8; RESULT_BUF],
            result_slab_used: 0,
            goal_buffer: [0u8; GOAL_BUF],
            feedback_buffer: [0u8; FEEDBACK_BUF],
            cancel_buffer: [0u8; CANCEL_BUF],
        }
    }

    /// Try to receive a goal request from the send_goal service.
    ///
    /// Returns the parsed GoalUuid, sequence number, and data length.
    /// The full CDR data (including GoalUuid) remains in `goal_buffer`.
    pub(crate) fn try_recv_goal_request(&mut self) -> Result<Option<RawGoalRequest>, NodeError> {
        // Capture buf base ptr before borrowing through `take_request`
        // so we can recover the data offset after the borrow ends.
        // DDS-style backends place a sequence-number prefix before the
        // CDR payload; reading the buffer from offset 0 unconditionally
        // would feed the prefix bytes to the deserializer.
        let buf_start = self.goal_buffer.as_ptr() as usize;
        // Phase 120: NoData (no pending request) is the steady-state
        // expected condition — collapse it to `Ok(None)` instead of
        // surfacing as ServiceRequestFailed. Any other transport
        // error remains ServiceRequestFailed.
        let request = match self.send_goal_server.take_request(&mut self.goal_buffer) {
            Ok(opt) => opt,
            Err(TransportError::NoData) => return Ok(None),
            // issue 1088 — pending but no free reply slot: keep the kind.
            Err(TransportError::WouldBlock) => {
                return Err(NodeError::Transport(TransportError::WouldBlock));
            }
            Err(_) => return Err(NodeError::Transport(TransportError::ServiceRequestFailed)),
        };

        let request = match request {
            Some(r) => r,
            None => return Ok(None),
        };

        let data_offset = (request.data.as_ptr() as usize).saturating_sub(buf_start);
        let data_len = request.data.len();
        let sequence_number = request.sequence_number;
        #[allow(clippy::drop_non_drop)]
        drop(request);

        let mut reader =
            CdrReader::new_with_header(&self.goal_buffer[data_offset..data_offset + data_len])
                .map_err(|_| NodeError::Transport(TransportError::DeserializationError))?;

        let goal_id = read_goal_id(&mut reader)?;

        Ok(Some(RawGoalRequest {
            goal_id,
            sequence_number,
            data_offset,
            data_len,
        }))
    }

    /// Get a reference to the goal buffer (valid after `try_recv_goal_request`).
    pub(crate) fn goal_buffer(&self) -> &[u8] {
        &self.goal_buffer
    }

    /// Accept a goal: records it, sends the acceptance reply, publishes status.
    ///
    /// # Ordering
    ///
    /// The goal is recorded in `active_goals` **before** the reply goes out,
    /// and the recording is rolled back if the reply fails. Issue 0322: this
    /// used to reply first and then `let _ = self.active_goals.push(...)`, so
    /// once `MAX_GOALS` (default 4) were active, a 5th `send_goal` was
    /// answered `accepted=true` and then dropped — no execution, no feedback,
    /// no result, no terminal status. An rclcpp/rclpy client that saw
    /// `accepted=true` waited on its result future forever.
    ///
    /// A full table is now answered truthfully with `accepted=false` via
    /// [`Self::reject_goal`], which is a contract the client already handles.
    pub(crate) fn accept_goal(&mut self, goal_id: GoalUuid, seq: i64) -> Result<(), NodeError> {
        // Serialize first: a serialization failure here must leave no trace,
        // and nothing below depends on the table.
        // Issue 2029 — the acceptance stamp: written into the reply (upstream's
        // `SendGoal_Response.stamp`) and kept for cancel-before.
        let stamp = Self::accept_stamp();
        let mut writer =
            crate::tx_writer(&mut self.cancel_buffer).map_err(|_| NodeError::BufferTooSmall)?;
        writer.write_u8(1).map_err(|_| NodeError::Serialization)?;
        writer
            .write_i32(stamp.sec)
            .map_err(|_| NodeError::Serialization)?;
        writer
            .write_u32(stamp.nanosec)
            .map_err(|_| NodeError::Serialization)?;
        let reply_len = writer.position();

        // Capacity is decided BEFORE anything reaches the wire, so a full
        // table becomes an honest rejection rather than a lie.
        if self
            .active_goals
            .push(RawActiveGoal {
                goal_id,
                status: GoalStatusCode::Accepted,
                stamp,
            })
            .is_err()
        {
            return self.reject_goal(seq);
        }

        if self
            .send_goal_server
            .send_response(seq, &self.cancel_buffer[..reply_len])
            .is_err()
        {
            // The client never learned it was accepted, so un-record it —
            // otherwise the slot leaks and lowers the effective capacity for
            // every later goal. `pop` removes the entry pushed just above:
            // `&mut self` means nothing else can have touched the table.
            self.active_goals.pop();
            return Err(NodeError::ServiceReplyFailed);
        }

        // Past this point the acceptance is on the wire and irreversible.
        //
        // The status-array publish is therefore NOT propagated: both C and C++
        // callers collapse `Err` to a generic error code
        // (`nros-c/src/action/server.rs`, `nros-cpp/src/action.rs`), so
        // returning one here would report "accept failed" for a goal that IS
        // accepted and running — inviting the caller to reject or retry it.
        // The client already holds `accepted=true` and will still receive the
        // result; a missed status sample is degraded, not broken. Issue 0322
        // proposed propagating this; see that issue for why it is deliberately
        // not done.
        let _status = self.publish_status_array();
        Ok(())
    }

    /// Issue 2029 — "now" for a goal being accepted, on the ROS clock (see
    /// [`RawActiveGoal::stamp`]).
    fn accept_stamp() -> Time {
        nros_core::clock::Clock::ros_time().now()
    }

    /// Reject a goal: sends the rejection reply.
    pub(crate) fn reject_goal(&mut self, seq: i64) -> Result<(), NodeError> {
        // Serialize response: accepted=false + stamp
        let mut writer =
            crate::tx_writer(&mut self.cancel_buffer).map_err(|_| NodeError::BufferTooSmall)?;
        writer.write_u8(0).map_err(|_| NodeError::Serialization)?;
        writer.write_i32(0).map_err(|_| NodeError::Serialization)?;
        writer.write_u32(0).map_err(|_| NodeError::Serialization)?;
        let reply_len = writer.position();

        self.send_goal_server
            .send_response(seq, &self.cancel_buffer[..reply_len])
            .map_err(|_| NodeError::ServiceReplyFailed)
    }

    /// Publish feedback with raw CDR bytes.
    ///
    /// Writes GoalUuid framing + raw feedback bytes into the feedback buffer
    /// and publishes.
    pub(crate) fn publish_feedback_raw(
        &mut self,
        goal_id: &GoalUuid,
        feedback_cdr: &[u8],
    ) -> Result<(), NodeError> {
        // CDR header + GoalUuid + feedback must fit in FEEDBACK_BUF. Issue 2014 —
        // the framing from `action_frame`; this read `4 + 20`, the pre-233.6
        // GoalUuid with a sequence-length prefix.
        let needed = crate::action_frame::FEEDBACK_PAYLOAD_OFFSET + feedback_cdr.len();
        if needed > FEEDBACK_BUF {
            return Err(NodeError::BufferTooSmall);
        }

        let mut writer =
            crate::tx_writer(&mut self.feedback_buffer).map_err(|_| NodeError::BufferTooSmall)?;

        write_goal_id(&mut writer, goal_id)?;

        // Copy raw feedback bytes directly after GoalUuid
        let pos = writer.position();
        if pos + feedback_cdr.len() > FEEDBACK_BUF {
            return Err(NodeError::BufferTooSmall);
        }
        self.feedback_buffer[pos..pos + feedback_cdr.len()].copy_from_slice(feedback_cdr);
        let len = pos + feedback_cdr.len();

        self.feedback_publisher
            .publish_raw(&self.feedback_buffer[..len])
            // Issue 2978 -- the backend's own refusal (MessageTooLarge, WouldBlock,
            // SessionLost ...), not a flattened PublishFailed.
            .map_err(NodeError::Transport)
    }

    /// Set a goal's status and publish the updated GoalStatusArray.
    pub(crate) fn set_goal_status(&mut self, goal_id: &GoalUuid, status: GoalStatusCode) {
        for goal in &mut self.active_goals {
            if goal.goal_id.uuid == goal_id.uuid {
                goal.status = status;
                break;
            }
        }
        let _ = self.publish_status_array();
    }

    /// Compact the result slab: walk the retained entries in offset order,
    /// move each survivor down to the first free byte, and rewrite its offset.
    ///
    /// Issue 0796. `completed_results` is ordered by `offset` (see
    /// [`CompletedResultEntry`]), so `write <= entry.offset` at every step and
    /// the `copy_within` can never clobber an entry that has not moved yet.
    /// Bounded work: at most `MAX_GOALS` (default 4) moves totalling at most
    /// `RESULT_BUF` bytes, and only on a reclamation.
    fn compact_result_slab(&mut self) {
        let mut write = 0usize;
        for entry in self.completed_results.iter_mut() {
            debug_assert!(
                write <= entry.offset,
                "completed_results must stay in increasing-offset order"
            );
            if entry.offset != write {
                self.result_slab
                    .copy_within(entry.offset..entry.offset + entry.len, write);
                entry.offset = write;
            }
            write += entry.len;
        }
        self.result_slab_used = write;
    }

    /// Drop the retained result for `goal_id`, if any, and compact.
    /// Returns `true` when an entry was dropped.
    fn drop_completed_result(&mut self, goal_id: &GoalUuid) -> bool {
        match self
            .completed_results
            .iter()
            .position(|e| e.goal_id.uuid == goal_id.uuid)
        {
            Some(idx) => {
                self.completed_results.remove(idx);
                self.compact_result_slab();
                true
            }
            None => false,
        }
    }

    /// Reclaim exactly one completed result. Returns `false` when there is
    /// nothing left to reclaim.
    ///
    /// **Eviction policy** (issue 0796). rcl keeps a terminated goal's result
    /// until it has been collected *and* a per-goal `result_timeout` elapses,
    /// then `rcl_action_expire_goals()` reclaims it. We have no clock in the
    /// core — every RTOS port spells one differently and the core is `no_std`
    /// with no time source threaded through it — so reclamation is **on demand
    /// and priority-ordered** instead of timed:
    ///
    /// 1. the oldest **delivered** result (a client already has these bytes;
    ///    this is the case rcl's timeout is really for), else
    /// 2. the oldest result overall.
    ///
    /// Rule 1 means a fetched result never pins storage. Rule 2 means a client
    /// that asks for nothing cannot wedge the server: its stale result is
    /// displaced by newer ones rather than blocking every later goal. A goal
    /// evicted under rule 2 whose client asks *later* is answered
    /// `GoalStatusCode::Unknown` with the default result by
    /// [`try_handle_get_result_raw`](Self::try_handle_get_result_raw) — degraded,
    /// but an answer, where the pre-0796 code left the requester hanging
    /// forever.
    fn evict_one_completed_result(&mut self) -> bool {
        if self.completed_results.is_empty() {
            return false;
        }
        let idx = self
            .completed_results
            .iter()
            .position(|e| e.delivered)
            .unwrap_or(0);
        self.completed_results.remove(idx);
        self.compact_result_slab();
        true
    }

    /// Make room for one more entry of `needed` bytes, reclaiming completed
    /// results as required.
    ///
    /// `Err(NodeError::BufferTooSmall)` means the result can never be retained
    /// because it exceeds `RESULT_BUF` outright — an empty slab would not hold
    /// it either, so the caller must raise the action server's `RESULT_BUF`.
    /// That is the ONLY failure: a full slab or a full entry table is
    /// reclaimed, not refused.
    fn reserve_result_space(&mut self, needed: usize) -> Result<(), NodeError> {
        if needed > RESULT_BUF {
            return Err(NodeError::BufferTooSmall);
        }
        loop {
            if self.completed_results.len() < MAX_GOALS
                && RESULT_BUF - self.result_slab_used >= needed
            {
                return Ok(());
            }
            if !self.evict_one_completed_result() {
                // Unreachable while `needed <= RESULT_BUF` and `MAX_GOALS >= 1`,
                // but the loop must not spin on a degenerate instantiation.
                return Err(NodeError::BufferTooSmall);
            }
        }
    }

    /// Mark `goal_id`'s retained result as fetched, making it the first
    /// candidate for reclamation.
    fn mark_result_delivered(&mut self, goal_id: &GoalUuid) {
        for entry in self.completed_results.iter_mut() {
            if entry.goal_id.uuid == goal_id.uuid {
                entry.delivered = true;
                break;
            }
        }
    }

    /// Reclaim every completed result whose `get_result` reply has already been
    /// sent — nano-ros's analogue of `rcl_action_expire_goals()`. Returns the
    /// number of entries reclaimed.
    ///
    /// Calling this is **optional**: [`complete_goal_raw`](Self::complete_goal_raw)
    /// reclaims on demand, so a server that never calls it still runs forever.
    /// It exists for a server that would rather return the memory eagerly (e.g.
    /// before a long idle period) than at the next completion.
    pub(crate) fn expire_completed_results(&mut self) -> usize {
        let before = self.completed_results.len();
        self.completed_results.retain(|e| !e.delivered);
        let removed = before - self.completed_results.len();
        if removed > 0 {
            self.compact_result_slab();
        }
        removed
    }

    /// Number of completed results currently retained.
    pub(crate) fn completed_result_count(&self) -> usize {
        self.completed_results.len()
    }

    /// Bytes of the result slab currently held by retained results.
    pub(crate) fn result_slab_used(&self) -> usize {
        self.result_slab_used
    }

    /// Is `goal_id` a goal this server still knows about?
    ///
    /// rcl's `rcl_action_server_goal_exists` — phase-417 W4.b, ledger row
    /// `c:action_server_goal_exists`. rcl searches the server's goal-handle
    /// table, which retains a goal after it terminates until
    /// `rcl_action_expire_goals` reclaims it, so a terminated-but-unreclaimed
    /// goal EXISTS there. Ours asks the same question over the two places a
    /// goal can live here: the active set, and the completed-result slab.
    ///
    /// Both halves are load-bearing, and that is why this row could not be
    /// closed as a documentation fix pointing at the status lookup. A status
    /// lookup reads the ACTIVE set only, so it answers "not found" — which the
    /// C surface maps to `RCLC_RET_NOT_FOUND` — for a goal that has completed
    /// and whose result is still sitting there to be fetched. "Not found" and
    /// "does not exist" therefore disagreed over exactly the window in which a
    /// client is expected to call `get_result`.
    pub(crate) fn goal_exists(&self, goal_id: &GoalUuid) -> bool {
        self.active_goals
            .iter()
            .any(|g| g.goal_id.uuid == goal_id.uuid)
            || self.has_completed_result(goal_id)
    }

    /// `true` while `goal_id`'s completed result is still retained (i.e. a
    /// `get_result` for it would be answered from the slab rather than as
    /// `Unknown`).
    pub(crate) fn has_completed_result(&self, goal_id: &GoalUuid) -> bool {
        self.completed_results
            .iter()
            .any(|e| e.goal_id.uuid == goal_id.uuid)
    }

    // GitHub #6840.
    /// Complete a goal: remove from active, store its response in the slab,
    /// publish status.
    ///
    /// `response_cdr` is a serialized `GetResult_Response` (header included,
    /// the status a placeholder this sets on each reply), not the result
    /// alone: ROS encodes the reply as one stream, so a result serialized on
    /// its own and appended after the status is misaligned for any result
    /// whose first member is narrower than 4 bytes or, under XCDR1, holds an
    /// 8-byte member. Produce it with
    /// `nros_core::encode_get_result_response`.
    ///
    /// The goal moves from `active_goals` to `completed_results`, and the
    /// status array published at the end of this function carries BOTH lists
    /// (issue 1361), so the terminal status is on the wire. See
    /// [`publish_status_array`](Self::publish_status_array) for how long it
    /// stays there.
    ///
    /// One case still publishes no terminal entry, and it is the `Err` arm
    /// below: when `response_cdr` exceeds `RESULT_BUF` the goal enters NEITHER
    /// list, so the array omits it exactly as it omitted every terminated goal
    /// before 1361. That is not a regression — it was already the behaviour —
    /// and the fix for it is the one this function's `Err` already names: raise
    /// `RESULT_BUF`.
    ///
    /// # Errors
    ///
    /// `NodeError::BufferTooSmall` when `response_cdr` is larger than
    /// `RESULT_BUF` and therefore cannot be retained for a later `get_result`.
    /// Any client already waiting on `~/_action/get_result` is still answered
    /// (straight from `response_cdr`), and a status array is still published —
    /// but it carries no entry for this goal (see above), and a *later*
    /// `get_result` for it gets `GoalStatusCode::Unknown`. Raise the server's
    /// `RESULT_BUF`.
    ///
    /// Issue 0796: this returned `()`, so the pre-fix slab exhaustion — the
    /// server silently dropping every result once the bump allocator hit
    /// `RESULT_BUF`, and silently stranding every waiting requester with it —
    /// was invisible to the caller. A full slab is no longer a failure at all
    /// (it is reclaimed), and the one remaining failure is reported.
    pub(crate) fn complete_goal_raw(
        &mut self,
        goal_id: &GoalUuid,
        status: GoalStatusCode,
        response_cdr: &[u8],
    ) -> Result<(), NodeError> {
        let result_cdr = response_cdr;
        // Remove from active goals
        if let Some(pos) = self
            .active_goals
            .iter()
            .position(|g| g.goal_id.uuid == goal_id.uuid)
        {
            self.active_goals.swap_remove(pos);
        }

        // Re-completing a goal replaces its retained result rather than
        // stacking a second copy of it in the slab.
        self.drop_completed_result(goal_id);

        // Store result CDR in the slab, reclaiming older results if needed.
        let stored = match self.reserve_result_space(result_cdr.len()) {
            Ok(()) => {
                let offset = self.result_slab_used;
                let end = offset + result_cdr.len();
                self.result_slab[offset..end].copy_from_slice(result_cdr);
                self.result_slab_used = end;
                // `reserve_result_space` guaranteed a free entry slot.
                let pushed = self
                    .completed_results
                    .push(CompletedResultEntry {
                        goal_id: *goal_id,
                        status,
                        offset,
                        len: result_cdr.len(),
                        delivered: false,
                    })
                    .is_ok();
                debug_assert!(pushed, "reserve_result_space must leave an entry slot");
                Some((offset, result_cdr.len()))
            }
            Err(_) => None,
        };

        // Phase 237 — flush any get_result requests that arrived while this goal
        // was still active. Reply to each held requester via its retained
        // `sequence_number`.
        //
        // Issue 0796: this used to be skipped entirely when the result could not
        // be stored, so an oversized (or, pre-fix, merely unlucky) result left
        // an `rclcpp_action` client waiting on its result future forever. The
        // waiter is now answered from `result_cdr` directly when the slab could
        // not take it — the bytes are right here; only the *retention* failed.
        let mut delivered_any = false;
        let mut i = 0;
        while i < self.pending_get_results.len() {
            if self.pending_get_results[i].goal_id.uuid == goal_id.uuid {
                let seq = self.pending_get_results[i].sequence_number;
                // swap_remove moves the last entry into slot `i`; re-check `i`.
                let _ = self.pending_get_results.swap_remove(i);
                let sent = match stored {
                    Some((offset, len)) => {
                        self.reply_get_result_from_slab(seq, status, offset, len)
                    }
                    None => self.reply_get_result_bytes(seq, status, result_cdr),
                };
                delivered_any |= sent.is_ok();
            } else {
                i += 1;
            }
        }
        if delivered_any {
            self.mark_result_delivered(goal_id);
        }

        let _ = self.publish_status_array();

        if stored.is_some() {
            Ok(())
        } else {
            Err(NodeError::BufferTooSmall)
        }
    }

    /// Phase 122.3.c.6.e — register a `Waker` that fires when a new
    /// send_goal request arrives. Event-driven action servers
    /// register here in place of polling `try_recv_goal_request` on
    /// a timer.
    pub(crate) fn register_goal_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ServiceTrait;
        self.send_goal_server.register_waker(waker)
    }

    /// Phase 122.3.c.6.e — register a `Waker` that fires when a
    /// cancel-goal request arrives.
    pub(crate) fn register_cancel_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ServiceTrait;
        self.cancel_goal_server.register_waker(waker)
    }

    /// Phase 122.3.c.6.e — register a `Waker` that fires when a
    /// get_result query arrives.
    pub(crate) fn register_get_result_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ServiceTrait;
        self.get_result_server.register_waker(waker)
    }

    /// Phase 122.3.c.6.d — peek a pending cancel-goal request without
    /// generating a reply. Returns the goal_id named in the request,
    /// the matching service sequence number (use it with
    /// [`send_cancel_reply`](Self::send_cancel_reply)), and the
    /// goal's current status (`GoalStatusCode::Unknown` if no such
    /// active goal). Returns `Ok(None)` when no cancel request is
    /// pending.
    ///
    /// Used by L1 polling-mode action servers (nros-c / nros-cpp C
    /// FFI) that want to drive cancel-decision policy without
    /// passing a Rust closure across the C ABI. See the matching
    /// [`send_cancel_reply`](Self::send_cancel_reply) for the reply
    /// side. The high-level closure-based
    /// [`try_handle_cancel`](Self::try_handle_cancel) keeps working
    /// and now delegates to this pair.
    pub(crate) fn try_recv_cancel_request(
        &mut self,
    ) -> Result<Option<PendingCancelRequest>, NodeError> {
        let buf_start = self.cancel_buffer.as_ptr() as usize;
        let request = match self
            .cancel_goal_server
            .take_request(&mut self.cancel_buffer)
        {
            Ok(Some(r)) => r,
            Ok(None) | Err(TransportError::NoData) => return Ok(None),
            // issue 1088 — pending but no free reply slot: keep the kind.
            Err(TransportError::WouldBlock) => {
                return Err(NodeError::Transport(TransportError::WouldBlock));
            }
            Err(_) => return Err(NodeError::Transport(TransportError::ServiceRequestFailed)),
        };

        let data_offset = (request.data.as_ptr() as usize).saturating_sub(buf_start);
        let data_len = request.data.len();
        let sequence_number = request.sequence_number;
        #[allow(clippy::drop_non_drop)]
        drop(request);

        let mut reader =
            CdrReader::new_with_header(&self.cancel_buffer[data_offset..data_offset + data_len])
                .map_err(|_| NodeError::Transport(TransportError::DeserializationError))?;

        let goal_id = read_goal_id(&mut reader)?;
        let current_status = self.find_goal_status(&goal_id);

        Ok(Some(PendingCancelRequest {
            goal_id,
            sequence_number,
            current_status,
        }))
    }

    /// Phase 122.3.c.6.d — send the reply to a previously-peeked
    /// cancel-goal request. `sequence_number` must match the value
    /// returned by [`try_recv_cancel_request`](Self::try_recv_cancel_request).
    ///
    /// `return_code` is the overall RPC status (`CancelResponseCode::Ok`
    /// = at least one cancel honoured; other variants = whole-request
    /// failure). `accepted` lists the goals that transition to
    /// `Canceling`; this function flips their stored status before
    /// publishing the status array.
    ///
    /// Issue 0796 — the parameter is a [`nros_core::CancelResponseCode`], not
    /// the per-goal [`nros_core::CancelResponse`] a cancel callback returns.
    /// The two were one type and their discriminants overlap with opposite
    /// meanings (`Reject`/`Ok` are both 0), so this signature is what stops a
    /// per-goal answer being written into the RPC field.
    pub(crate) fn send_cancel_reply(
        &mut self,
        sequence_number: i64,
        return_code: nros_core::CancelResponseCode,
        accepted: &[GoalUuid],
    ) -> Result<(), NodeError> {
        for id in accepted {
            self.set_goal_status(id, GoalStatusCode::Canceling);
        }

        let mut writer =
            crate::tx_writer(&mut self.goal_buffer).map_err(|_| NodeError::BufferTooSmall)?;
        writer
            .write_i8(return_code as i8)
            .map_err(|_| NodeError::Serialization)?;
        let count = u32::try_from(accepted.len()).unwrap_or(u32::MAX);
        writer
            .write_u32(count)
            .map_err(|_| NodeError::Serialization)?;
        for id in accepted {
            write_goal_id(&mut writer, id)?;
            // GoalInfo.stamp — the goal's acceptance stamp (issue 2029), zero
            // for an id this server does not hold.
            let stamp = self
                .active_goals
                .iter()
                .find(|g| g.goal_id.uuid == id.uuid)
                .map(|g| g.stamp)
                .unwrap_or_default();
            writer
                .write_i32(stamp.sec)
                .map_err(|_| NodeError::Serialization)?;
            writer
                .write_u32(stamp.nanosec)
                .map_err(|_| NodeError::Serialization)?;
        }
        let reply_len = writer.position();

        self.cancel_goal_server
            .send_response(sequence_number, &self.goal_buffer[..reply_len])
            .map_err(|_| NodeError::ServiceReplyFailed)?;

        if !accepted.is_empty() {
            let _ = self.publish_status_array();
        }

        Ok(())
    }

    /// Try to handle a cancel_goal request (type-agnostic) — upstream
    /// `rcl_action_process_cancel_request` + rclcpp's per-goal callback loop.
    ///
    /// Issue 2029 — the request's `GoalInfo` is read as a PAIR, the way
    /// `action_msgs/srv/CancelGoal` defines it:
    ///
    /// | goal id  | stamp    | goals selected                                   |
    /// |----------|----------|--------------------------------------------------|
    /// | zero     | zero     | every cancelable goal (cancel-all)               |
    /// | zero     | non-zero | every cancelable goal accepted at or before it   |
    /// | non-zero | zero     | that goal                                        |
    /// | non-zero | non-zero | that goal, plus those accepted at or before it   |
    ///
    /// A goal is cancelable while `Accepted` or `Executing`. `cancel_handler`
    /// is asked ONCE PER SELECTED GOAL; the goals it accepts move to
    /// `Canceling` and are listed in the reply's `goals_canceling`, each with
    /// its acceptance stamp. Return codes: a non-zero id naming no active goal
    /// answers `UnknownGoal` (or `GoalTerminated` when its result is still
    /// retained) without asking the handler, exactly as `rcl_action` does;
    /// otherwise an empty `goals_canceling` is `Rejected` and a non-empty one
    /// `Ok`. The status array is published once if anything moved.
    ///
    /// Before 2029 only the goal id was read: the zero id was an unknown goal,
    /// so cancel-all and cancel-before cancelled nothing — and the handler was
    /// asked about a goal that did not exist.
    ///
    /// Returns the goal id the request NAMED (zero for the two zero-id forms)
    /// and [`nros_core::CancelResponse::Accept`] if at least one goal moved to
    /// `Canceling`.
    pub(crate) fn try_handle_cancel(
        &mut self,
        mut cancel_handler: impl FnMut(&GoalUuid, GoalStatusCode) -> nros_core::CancelResponse,
    ) -> Result<Option<(GoalUuid, nros_core::CancelResponse)>, NodeError> {
        let Some(selection) = self.recv_cancel()? else {
            return Ok(None);
        };
        // (issue 0796) the handler answers about ONE goal; `reply_cancel`
        // carries the RPC-level return code.
        let mut accepted = [false; MAX_GOALS];
        for (slot, row) in accepted.iter_mut().zip(&selection.rows) {
            if let Some(row) = row {
                *slot =
                    cancel_handler(&row.goal_id, row.status) == nros_core::CancelResponse::Accept;
            }
        }
        let response = self.reply_cancel(&selection, &accepted)?;
        Ok(Some((selection.goal_id, response)))
    }

    /// The first half of [`try_handle_cancel`](Self::try_handle_cancel): take
    /// one pending `CancelGoal` request and select the goals it names, without
    /// asking anyone about them.
    ///
    /// The selection is a COPY of what the handler needs (id, status,
    /// acceptance stamp per goal), so the caller asks its handler with no
    /// borrow of this core held. A C handler may complete the goal it is
    /// asked about, which removes it from `active_goals` and moves the goals
    /// behind it; a handler asked from inside a loop over that array would
    /// have its answers applied to the wrong goals (phase-573 W2b).
    pub(crate) fn recv_cancel(&mut self) -> Result<Option<CancelSelection<MAX_GOALS>>, NodeError> {
        let buf_start = self.cancel_buffer.as_ptr() as usize;
        // Phase 120: NoData == steady-state idle; map to Ok(None).
        let request = match self
            .cancel_goal_server
            .take_request(&mut self.cancel_buffer)
        {
            Ok(Some(r)) => r,
            Ok(None) | Err(TransportError::NoData) => return Ok(None),
            // issue 1088 — pending but no free reply slot: keep the kind.
            Err(TransportError::WouldBlock) => {
                return Err(NodeError::Transport(TransportError::WouldBlock));
            }
            Err(_) => return Err(NodeError::Transport(TransportError::ServiceRequestFailed)),
        };

        let data_offset = (request.data.as_ptr() as usize).saturating_sub(buf_start);
        let data_len = request.data.len();
        let sequence_number = request.sequence_number;
        #[allow(clippy::drop_non_drop)]
        drop(request);

        let mut reader =
            CdrReader::new_with_header(&self.cancel_buffer[data_offset..data_offset + data_len])
                .map_err(|_| NodeError::Transport(TransportError::DeserializationError))?;

        let goal_id = read_goal_id(&mut reader)?;
        // GoalInfo.stamp (builtin_interfaces/Time). A pre-2029 nano-ros client
        // sent the id alone; a missing stamp reads as zero, which is what that
        // client meant.
        let stamp_sec = reader.read_i32().unwrap_or(0);
        let stamp_nanosec = reader.read_u32().unwrap_or(0);
        let request_stamp = Time::new(stamp_sec, stamp_nanosec);

        let (selected, early) = self.select_cancel_goals(&goal_id, request_stamp);
        let mut rows = [None; MAX_GOALS];
        for ((row, goal), picked) in rows.iter_mut().zip(&self.active_goals).zip(selected) {
            if picked {
                *row = Some(CancelRow {
                    goal_id: goal.goal_id,
                    status: goal.status,
                    stamp: goal.stamp,
                });
            }
        }
        Ok(Some(CancelSelection {
            goal_id,
            sequence_number,
            early,
            rows,
        }))
    }

    /// The second half of [`try_handle_cancel`](Self::try_handle_cancel):
    /// answer a [`recv_cancel`](Self::recv_cancel) selection. `accepted[i]`
    /// is the handler's answer for `selection.rows[i]`.
    ///
    /// Goals are found again BY ID, never by position, because the handler
    /// may have changed `active_goals`. An accepted goal still `Accepted` or
    /// `Executing` moves to `Canceling`; one the handler already finished
    /// keeps its terminal status. Either way it is listed in the reply's
    /// `goals_canceling`, with the acceptance stamp it had when selected.
    pub(crate) fn reply_cancel(
        &mut self,
        selection: &CancelSelection<MAX_GOALS>,
        accepted: &[bool; MAX_GOALS],
    ) -> Result<nros_core::CancelResponse, NodeError> {
        let canceling = || {
            selection
                .rows
                .iter()
                .zip(accepted)
                .filter_map(|(row, yes)| row.filter(|_| *yes))
        };
        let mut any = false;
        for row in canceling() {
            any = true;
            if let Some(goal) = self.active_goals.iter_mut().find(|g| {
                g.goal_id.uuid == row.goal_id.uuid
                    && matches!(
                        g.status,
                        GoalStatusCode::Accepted | GoalStatusCode::Executing
                    )
            }) {
                goal.status = GoalStatusCode::Canceling;
            }
        }

        let return_code = match selection.early {
            Some(code) => code,
            None if any => nros_core::CancelResponseCode::Ok,
            None => nros_core::CancelResponseCode::Rejected,
        };

        // Serialize response: return_code (i8) + goals_canceling (sequence of GoalInfo)
        let mut writer =
            crate::tx_writer(&mut self.goal_buffer).map_err(|_| NodeError::BufferTooSmall)?;
        writer
            .write_i8(return_code as i8)
            .map_err(|_| NodeError::Serialization)?;
        let count = canceling().count() as u32;
        writer
            .write_u32(count)
            .map_err(|_| NodeError::Serialization)?;
        for row in canceling() {
            write_goal_id(&mut writer, &row.goal_id)?;
            writer
                .write_i32(row.stamp.sec)
                .map_err(|_| NodeError::Serialization)?;
            writer
                .write_u32(row.stamp.nanosec)
                .map_err(|_| NodeError::Serialization)?;
        }
        let reply_len = writer.position();

        self.cancel_goal_server
            .send_response(selection.sequence_number, &self.goal_buffer[..reply_len])
            .map_err(|_| NodeError::ServiceReplyFailed)?;

        if any {
            let _ = self.publish_status_array();
        }

        Ok(if any {
            nros_core::CancelResponse::Accept
        } else {
            nros_core::CancelResponse::Reject
        })
    }

    /// Issue 2029 — which active goals a `CancelGoal` request selects, and the
    /// return code that ends it before any handler runs. See
    /// [`try_handle_cancel`](Self::try_handle_cancel) for the table.
    fn select_cancel_goals(
        &self,
        goal_id: &GoalUuid,
        request_stamp: Time,
    ) -> ([bool; MAX_GOALS], Option<nros_core::CancelResponseCode>) {
        let mut selected = [false; MAX_GOALS];
        let zero_id = goal_id.uuid == [0u8; 16];
        let zero_stamp = request_stamp.sec == 0 && request_stamp.nanosec == 0;
        let cancelable = |g: &RawActiveGoal| {
            matches!(
                g.status,
                GoalStatusCode::Accepted | GoalStatusCode::Executing
            )
        };
        let before = |g: &RawActiveGoal| g.stamp.to_nanos() <= request_stamp.to_nanos();

        if !zero_id {
            match self
                .active_goals
                .iter()
                .position(|g| g.goal_id.uuid == goal_id.uuid)
            {
                Some(i) => {
                    if cancelable(&self.active_goals[i]) {
                        selected[i] = true;
                    }
                }
                None => {
                    let code = if self
                        .completed_results
                        .iter()
                        .any(|c| c.goal_id.uuid == goal_id.uuid)
                    {
                        nros_core::CancelResponseCode::GoalTerminated
                    } else {
                        nros_core::CancelResponseCode::UnknownGoal
                    };
                    return (selected, Some(code));
                }
            }
            if zero_stamp {
                return (selected, None);
            }
        }
        for (i, g) in self.active_goals.iter().enumerate() {
            if cancelable(g) && (zero_stamp || before(g)) {
                selected[i] = true;
            }
        }
        (selected, None)
    }

    /// Try to handle a get_result request.
    ///
    /// A completed goal is answered with its stored response; an active one is
    /// deferred until it completes; an unknown one is answered with
    /// `default_response`, a serialized `GetResult_Response` holding the
    /// action type's DEFAULT result (`encode_get_result_response`), as rclcpp
    /// answers. Each response is sent with its status set.
    pub(crate) fn try_handle_get_result_raw(
        &mut self,
        default_response: &[u8],
    ) -> Result<Option<GoalUuid>, NodeError> {
        self.try_handle_get_result_with(|buf| {
            let out = buf
                .get_mut(..default_response.len())
                .ok_or(NodeError::BufferTooSmall)?;
            out.copy_from_slice(default_response);
            Ok(default_response.len())
        })
    }

    // GitHub #6839.
    /// [`Self::try_handle_get_result_raw`] with the default response written
    /// on demand: `default_response` serializes it into the reply buffer it is
    /// handed and returns its length. It runs only for a goal the server does
    /// not know, so a registration that cannot hold a default result as bytes
    /// pays nothing on every other poll.
    pub(crate) fn try_handle_get_result_with(
        &mut self,
        default_response: impl FnOnce(&mut [u8]) -> Result<usize, NodeError>,
    ) -> Result<Option<GoalUuid>, NodeError> {
        let buf_start = self.goal_buffer.as_ptr() as usize;
        // Phase 120: NoData == steady-state idle; map to Ok(None).
        let request = match self.get_result_server.take_request(&mut self.goal_buffer) {
            Ok(Some(r)) => r,
            Ok(None) | Err(TransportError::NoData) => return Ok(None),
            // issue 1088 — pending but no free reply slot: keep the kind.
            Err(TransportError::WouldBlock) => {
                return Err(NodeError::Transport(TransportError::WouldBlock));
            }
            Err(_) => return Err(NodeError::Transport(TransportError::ServiceRequestFailed)),
        };

        let data_offset = (request.data.as_ptr() as usize).saturating_sub(buf_start);
        let data_len = request.data.len();
        let sequence_number = request.sequence_number;
        #[allow(clippy::drop_non_drop)]
        drop(request);

        let mut reader =
            CdrReader::new_with_header(&self.goal_buffer[data_offset..data_offset + data_len])
                .map_err(|_| NodeError::Transport(TransportError::DeserializationError))?;

        let goal_id = read_goal_id(&mut reader)?;

        // Look up in completed results
        let completed = self
            .completed_results
            .iter()
            .find(|c| c.goal_id.uuid == goal_id.uuid);

        if let Some(entry) = completed {
            // Completed: send status + stored result CDR from the slab.
            let (off, len, status) = (entry.offset, entry.len, entry.status);
            self.reply_get_result_from_slab(sequence_number, status, off, len)?;
            // Issue 0796 — the client now holds these bytes, so this entry
            // becomes the first candidate for reclamation.
            self.mark_result_delivered(&goal_id);
        } else if self
            .active_goals
            .iter()
            .any(|g| g.goal_id.uuid == goal_id.uuid)
        {
            // Active goal → DEFER (Phase 237). `rclcpp_action` sends get_result
            // right after acceptance and expects the reply only once the goal
            // terminates; replying now with a non-terminal status makes the
            // client treat an unfinished goal as done. Hold the request's
            // correlation token; `complete_goal_raw` flushes it. The backend
            // retains the reply token keyed by `sequence_number`.
            if self
                .pending_get_results
                .push(PendingGetResult {
                    goal_id,
                    sequence_number,
                })
                .is_err()
            {
                // Table full — fail loud rather than silently strand the
                // requester (caller surfaces it; the request is not re-queued).
                return Err(NodeError::BufferTooSmall);
            }
        } else {
            // Unknown goal → reply immediately with UNKNOWN + default result.
            // Issue 0796: a goal whose result was reclaimed (evicted by a newer
            // completion) lands here too. That is deliberate — an honest
            // `Unknown` beats an unanswered query.
            let len = default_response(&mut self.goal_buffer[..])?;
            self.send_get_result_reply(sequence_number, GoalStatusCode::Unknown, len)?;
        }

        Ok(Some(goal_id))
    }

    // GitHub #6840.
    /// Send a `get_result` reply: `response` is a serialized
    /// `GetResult_Response` (encapsulation header included, the status a
    /// placeholder), copied into `goal_buffer` with its status set to
    /// `status`. ROS encodes the reply as ONE stream `{int8 status; Result
    /// result}`, so the producer serialized the whole response; only the
    /// status byte is written here, at the offset the representation puts it.
    fn reply_get_result_bytes(
        &mut self,
        sequence_number: i64,
        status: GoalStatusCode,
        response: &[u8],
    ) -> Result<(), NodeError> {
        if response.len() > GOAL_BUF {
            return Err(NodeError::BufferTooSmall);
        }
        self.goal_buffer[..response.len()].copy_from_slice(response);
        self.send_get_result_reply(sequence_number, status, response.len())
    }

    /// [`Self::reply_get_result_bytes`] from the completed-results slab.
    /// `goal_buffer` and `result_slab` are disjoint fields, so the copy does
    /// not alias.
    fn reply_get_result_from_slab(
        &mut self,
        sequence_number: i64,
        status: GoalStatusCode,
        slab_offset: usize,
        slab_len: usize,
    ) -> Result<(), NodeError> {
        if slab_len > GOAL_BUF {
            return Err(NodeError::BufferTooSmall);
        }
        self.goal_buffer[..slab_len]
            .copy_from_slice(&self.result_slab[slab_offset..slab_offset + slab_len]);
        self.send_get_result_reply(sequence_number, status, slab_len)
    }

    /// Set the status of the response in `goal_buffer[..len]` and send it.
    fn send_get_result_reply(
        &mut self,
        sequence_number: i64,
        status: GoalStatusCode,
        len: usize,
    ) -> Result<(), NodeError> {
        nros_core::set_get_result_status(&mut self.goal_buffer[..len], status as i8)
            .map_err(|_| NodeError::Serialization)?;
        self.get_result_server
            .send_response(sequence_number, &self.goal_buffer[..len])
            .map_err(|_| NodeError::ServiceReplyFailed)
    }

    /// Get the number of active goals.
    pub(crate) fn active_goal_count(&self) -> usize {
        self.active_goals.len()
    }

    /// Get a reference to all active goals.
    pub(crate) fn active_goals(&self) -> &[RawActiveGoal] {
        &self.active_goals
    }

    /// Issue 2029 — the acceptance stamp of an active goal, zero if unknown.
    pub(crate) fn goal_stamp(&self, goal_id: &GoalUuid) -> Time {
        self.active_goals
            .iter()
            .find(|g| g.goal_id.uuid == goal_id.uuid)
            .map(|g| g.stamp)
            .unwrap_or_default()
    }

    /// Find the status of a goal (active or unknown).
    pub(crate) fn find_goal_status(&self, goal_id: &GoalUuid) -> GoalStatusCode {
        self.active_goals
            .iter()
            .find(|g| g.goal_id.uuid == goal_id.uuid)
            .map(|g| g.status)
            .unwrap_or(GoalStatusCode::Unknown)
    }

    /// Compile-time bound on the status array (issue 1361).
    ///
    /// `publish_status_array` now writes up to `2 * MAX_GOALS` entries, and the
    /// scratch buffer is a fixed [`STATUS_ARRAY_BUF`]. An instantiation whose
    /// worst case does not fit would not fail loudly — `CdrWriter` would answer
    /// `BufferTooSmall`, `publish_status_array` would return `Err`, and every
    /// caller discards that with `let _ =`, so the terminal status would go
    /// missing exactly the way 1361 is about. That silent overflow was reachable
    /// BEFORE this change too (at `MAX_GOALS > 18`, active goals alone); nothing
    /// guarded it. This is the guard, and it names the numbers.
    ///
    /// 512 bytes hold 18 entries, so `MAX_GOALS` may be at most 9. The default
    /// is 4 and no in-tree instantiation exceeds it.
    const STATUS_ARRAY_FITS: () = assert!(
        status_array_bytes(2 * MAX_GOALS) <= STATUS_ARRAY_BUF,
        "MAX_GOALS is too large for STATUS_ARRAY_BUF: the status array carries \
         active goals AND retained completed results, i.e. up to 2 * MAX_GOALS \
         entries of 28 bytes. 512 bytes hold 18 entries, so MAX_GOALS <= 9."
    );

    /// Publish the current `GoalStatusArray` on the status topic.
    ///
    /// The array carries **active goals and retained completed results**, not
    /// active goals alone (issue 1361, option 2). Before that, a terminated goal
    /// left `active_goals` in `complete_goal_raw`'s first statement and the
    /// publish at the end of the same function was therefore structurally
    /// guaranteed to omit the goal it was about: every client saw ACCEPTED and
    /// then an empty array, on every backend, and a transient-local late joiner
    /// retained that empty array.
    ///
    /// **The visibility promise this makes, which is NOT upstream's.**
    /// `rcl_action` retires a terminated goal on a per-goal `result_timeout`
    /// (15 minutes by default). The core has no clock, so a nano-ros action
    /// server promises instead: *a terminated goal stays in `/status` until its
    /// result is reclaimed* — that is, until the client fetches it and
    /// [`expire_completed_results`](Self::expire_completed_results) runs, or
    /// until `MAX_GOALS` newer goals displace it through
    /// `evict_one_completed_result`. It is a
    /// rule a caller can reason about, and it is the closest thing to upstream
    /// reachable without a time source; it is deliberately not a duration.
    ///
    /// Reclamation itself does NOT republish, which is what the late joiner
    /// rides on: the last sample the publisher retained still names the terminal
    /// status after the result behind it has been returned to the slab.
    ///
    /// Consequence for a reader: an entry in the array is no longer necessarily
    /// an ACTIVE goal, so a count of entries is not a count of active goals —
    /// read each entry's `status`. That is what `rcl_action` has always
    /// published, so a stock `rclcpp_action` client already does it, and
    /// nothing in this tree subscribes to `/status` at all
    /// (`ActionClientCore` holds three service clients and a feedback
    /// subscriber, no status subscriber). Callers wanting the active count have
    /// [`active_goal_count`](Self::active_goal_count), which still reads
    /// `active_goals` alone.
    pub(crate) fn publish_status_array(&self) -> Result<(), NodeError> {
        // Force the bound above to be evaluated for this instantiation.
        let () = Self::STATUS_ARRAY_FITS;

        let mut buf = [0u8; STATUS_ARRAY_BUF];
        let mut writer = crate::tx_writer(&mut buf).map_err(|_| NodeError::BufferTooSmall)?;

        let entries = self.active_goals.len() + self.completed_results.len();
        writer
            .write_u32(entries as u32)
            .map_err(|_| NodeError::Serialization)?;

        for goal in &self.active_goals {
            let info = GoalInfo::new(goal.goal_id, goal.stamp.sec, goal.stamp.nanosec);
            let stamped = GoalStatusStamped::new(info, goal.status);
            stamped
                .serialize(&mut writer)
                .map_err(|_| NodeError::Serialization)?;
        }

        for done in &self.completed_results {
            let stamped = GoalStatusStamped::new(GoalInfo::with_id(done.goal_id), done.status);
            stamped
                .serialize(&mut writer)
                .map_err(|_| NodeError::Serialization)?;
        }

        let len = writer.position();
        self.status_publisher
            .publish_raw(&buf[..len])
            // Issue 2978 -- the backend's own refusal (MessageTooLarge, WouldBlock,
            // SessionLost ...), not a flattened PublishFailed.
            .map_err(NodeError::Transport)
    }
}

// ============================================================================
// ActionClientCore
// ============================================================================

/// Type-agnostic action client core handling the raw-bytes protocol.
///
/// The typed [`ActionClient`](super::handles::ActionClient) wraps this
/// and adds serialization/deserialization at the boundary.
pub struct ActionClientCore<
    const GOAL_BUF: usize = { crate::config::DEFAULT_RX_BUF_SIZE },
    const RESULT_BUF: usize = { crate::config::DEFAULT_RX_BUF_SIZE },
    const FEEDBACK_BUF: usize = { crate::config::DEFAULT_RX_BUF_SIZE },
> {
    pub(crate) send_goal_client: session::RmwServiceClient,
    pub(crate) cancel_goal_client: session::RmwServiceClient,
    pub(crate) get_result_client: session::RmwServiceClient,
    pub(crate) feedback_subscriber: session::RmwSubscriber,
    pub(crate) goal_buffer: [u8; GOAL_BUF],
    pub(crate) result_buffer: [u8; RESULT_BUF],
    pub(crate) feedback_buffer: [u8; FEEDBACK_BUF],
    pub(crate) goal_counter: u64,
    /// Phase 84.D3: per-sub-client in-flight flags. Each of the three
    /// sub-clients (send_goal / cancel / get_result) is an independent
    /// request/reply channel and tracks its own "unconsumed reply"
    /// state. Cleared by `Promise::take` on success.
    pub(crate) in_flight_send_goal: bool,
    pub(crate) in_flight_cancel: bool,
    pub(crate) in_flight_get_result: bool,
    /// Issue 2009 — the requests each sub-client has in flight, keyed by the
    /// sequence id the backend assigned and carrying the goal each one is
    /// about. A reply is attributed to the goal of the request it NAMES, and a
    /// reply naming no pending request (an abandoned one's) is dropped. Before
    /// this, every reply was attributed to the most recently SENT goal
    /// (`goal_counter`), so two goals in flight swapped acceptances and
    /// results, and an abandoned `get_result`'s late reply answered the next.
    pub(crate) pending_send_goal: ActionRequests,
    pub(crate) pending_cancel: ActionRequests,
    pub(crate) pending_get_result: ActionRequests,
}

/// One action sub-client's requests in flight: at most
/// [`MAX_CONCURRENT_GOALS`](crate::limits::MAX_CONCURRENT_GOALS) — the number of
/// goals a server holds at once — each keyed by its sequence id and carrying
/// its goal. A send past that is refused with
/// [`NodeError::RequestInFlight`] before it reaches the wire.
pub type ActionRequests =
    nros_rmw::RequestCorrelator<GoalUuid, { crate::limits::MAX_CONCURRENT_GOALS }>;

impl<const GOAL_BUF: usize, const RESULT_BUF: usize, const FEEDBACK_BUF: usize>
    ActionClientCore<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>
{
    // GitHub #6832.
    /// Wake `waker` on a reply to any of the three clients or on feedback.
    /// `true` only when every one of them can.
    pub(crate) fn register_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::{ClientTrait as _, Subscription as _};
        self.send_goal_client.register_waker(waker)
            & self.cancel_goal_client.register_waker(waker)
            & self.get_result_client.register_waker(waker)
            & self.feedback_subscriber.register_waker(waker)
    }

    /// Whether the action server's `send_goal` service is CURRENTLY visible.
    /// See `ActionClient::action_server_is_ready` for the semantic; the C and
    /// C++ `wait_for_action_server` bindings spin on this (phase-428 W13 — the
    /// asynchronous discovery pair they used to drive is gone).
    ///
    /// phase-379 W6 / issue 1008 — `Err` (the backend cannot answer) reports
    /// NOT ready. The deleted `is_server_ready` defaulted to `true`, so an
    /// image whose backend has no discovery claimed the server was up.
    /// Answering `false` makes a caller wait; answering `true` makes it send
    /// into the void.
    pub(crate) fn is_server_ready(&self) -> bool {
        matches!(self.server_readiness(), Ok(true))
    }

    /// The raw three-answer probe behind [`Self::is_server_ready`] — what a
    /// WAIT loop reads, through `ServerVisibility::of`, so that "the backend
    /// cannot know" ends the wait instead of being waited out (issue 1686).
    pub(crate) fn server_readiness(&self) -> Result<bool, nros_rmw::TransportError> {
        use nros_rmw::ClientTrait;
        self.send_goal_client.service_is_ready()
    }

    /// Issue 2360 — [`Self::new`]'s STATE written in place at `dst`, never on
    /// the stack: the core's three buffers (3 KiB at the default sizes) made
    /// the raw client's registration frame 13,972 B when it was built as a
    /// value and moved into the arena.
    ///
    /// Issue 2968 — the four endpoint handles are NOT written here. Passing
    /// them in by value kept all four live in the caller's frame at once
    /// (648 B each on the C backend), so the registration frame stayed over
    /// 4 KiB. Each is created and written into its field by
    /// `Executor::put_action_client_endpoint`, one at a time, after this.
    ///
    /// # Safety
    ///
    /// `dst` must be valid for writes of `Self` and properly aligned. On
    /// return every field EXCEPT the four endpoint handles
    /// (`send_goal_client`, `cancel_goal_client`, `get_result_client`,
    /// `feedback_subscriber`) is initialised; those four are still
    /// uninitialised, so `*dst` is not a valid `Self` until the caller has
    /// written them all. Until then it must not be read, dropped or
    /// referenced as a whole. [`Self::_every_field_is_written`] makes a field
    /// added later a compile error until one of the two writers covers it.
    pub(crate) unsafe fn init_state_in_place(dst: *mut Self) {
        use core::ptr::addr_of_mut;
        // SAFETY: the caller's contract — `dst` is valid and aligned, so each
        // field projection is too; every write targets a distinct field, and
        // none reads or drops the uninitialised destination (`write` and
        // `write_bytes` do neither).
        unsafe {
            addr_of_mut!((*dst).goal_buffer).write_bytes(0, 1);
            addr_of_mut!((*dst).result_buffer).write_bytes(0, 1);
            addr_of_mut!((*dst).feedback_buffer).write_bytes(0, 1);
            addr_of_mut!((*dst).goal_counter).write(0);
            addr_of_mut!((*dst).in_flight_send_goal).write(false);
            addr_of_mut!((*dst).in_flight_cancel).write(false);
            addr_of_mut!((*dst).in_flight_get_result).write(false);
            addr_of_mut!((*dst).pending_send_goal).write(ActionRequests::new());
            addr_of_mut!((*dst).pending_cancel).write(ActionRequests::new());
            addr_of_mut!((*dst).pending_get_result).write(ActionRequests::new());
        }
    }

    /// Never called: names every field with no `..`, so adding one to the
    /// struct fails to compile until it is written in place too: by
    /// [`Self::init_state_in_place`], or, for an endpoint handle, by
    /// `Executor::put_action_client_endpoint`.
    #[allow(dead_code)]
    fn _every_field_is_written(&self) {
        let Self {
            send_goal_client: _,
            cancel_goal_client: _,
            get_result_client: _,
            feedback_subscriber: _,
            goal_buffer: _,
            result_buffer: _,
            feedback_buffer: _,
            goal_counter: _,
            in_flight_send_goal: _,
            in_flight_cancel: _,
            in_flight_get_result: _,
            pending_send_goal: _,
            pending_cancel: _,
            pending_get_result: _,
        } = self;
    }

    /// Create a new action client core from the raw transport handles.
    pub(crate) fn new(
        send_goal_client: session::RmwServiceClient,
        cancel_goal_client: session::RmwServiceClient,
        get_result_client: session::RmwServiceClient,
        feedback_subscriber: session::RmwSubscriber,
    ) -> Self {
        Self {
            send_goal_client,
            cancel_goal_client,
            get_result_client,
            feedback_subscriber,
            goal_buffer: [0u8; GOAL_BUF],
            result_buffer: [0u8; RESULT_BUF],
            feedback_buffer: [0u8; FEEDBACK_BUF],
            goal_counter: 0,
            in_flight_send_goal: false,
            in_flight_cancel: false,
            in_flight_get_result: false,
            pending_send_goal: ActionRequests::new(),
            pending_cancel: ActionRequests::new(),
            pending_get_result: ActionRequests::new(),
        }
    }

    /// Send a goal with raw CDR bytes. Returns the generated GoalUuid.
    ///
    /// The `goal_cdr` bytes are the serialized goal data (without GoalUuid framing).
    /// This writes GoalUuid + goal_cdr into the goal buffer and sends the request.
    ///
    /// After calling, use `send_goal_client` and `result_buffer` to construct
    /// a Promise for the acceptance reply.
    pub(crate) fn send_goal_raw(&mut self, goal_cdr: &[u8]) -> Result<GoalUuid, NodeError> {
        // Issue 2009 — refuse BEFORE the counter moves or the request is sent.
        self.pending_send_goal
            .can_send()
            .map_err(|_| NodeError::RequestInFlight)?;
        self.goal_counter += 1;
        let mut goal_id = GoalUuid::default();
        let counter_bytes = self.goal_counter.to_le_bytes();
        goal_id.uuid[..8].copy_from_slice(&counter_bytes);

        let mut writer =
            crate::tx_writer(&mut self.goal_buffer).map_err(|_| NodeError::BufferTooSmall)?;

        write_goal_id(&mut writer, &goal_id)?;

        // Copy raw goal CDR bytes after GoalUuid
        let pos = writer.position();
        if pos + goal_cdr.len() > GOAL_BUF {
            return Err(NodeError::BufferTooSmall);
        }
        self.goal_buffer[pos..pos + goal_cdr.len()].copy_from_slice(goal_cdr);
        let req_len = pos + goal_cdr.len();

        let seq = self
            .send_goal_client
            .send_request_raw(&self.goal_buffer[..req_len])
            .map_err(|_| NodeError::ServiceRequestFailed)?;
        let _ = self.pending_send_goal.insert(seq, goal_id);

        Ok(goal_id)
    }

    /// Try to receive feedback (non-blocking, raw bytes).
    ///
    /// Returns the GoalUuid and total data length. The full CDR data
    /// (including GoalUuid) is in `feedback_buffer`.
    pub(crate) fn try_recv_feedback_raw(&mut self) -> Result<Option<(GoalUuid, usize)>, NodeError> {
        let data = self
            .feedback_subscriber
            .take_serialized(&mut self.feedback_buffer)
            .map_err(NodeError::Transport)?;

        let len = match data {
            Some(len) => len,
            None => return Ok(None),
        };

        let mut reader = CdrReader::new_with_header(&self.feedback_buffer[..len])
            .map_err(|_| NodeError::Transport(TransportError::DeserializationError))?;

        let goal_id = read_goal_id(&mut reader)?;

        Ok(Some((goal_id, len)))
    }

    /// Cancel a goal (non-blocking). Sends the cancel request.
    ///
    /// After calling, use `cancel_goal_client` and `result_buffer` to construct
    /// a Promise for the cancel response.
    pub(crate) fn send_cancel_request(&mut self, goal_id: &GoalUuid) -> Result<(), NodeError> {
        self.send_cancel_request_stamped(goal_id, 0, 0)
            .map(|_seq| ())
    }

    /// [`Self::send_cancel_request`] with the request's `GoalInfo.stamp` — issue 2027.
    ///
    /// `action_msgs/srv/CancelGoal` reads the pair (goal id, stamp): a zero id
    /// with a zero stamp cancels EVERY goal, a zero id with a stamp cancels
    /// the goals accepted at or before it, and a non-zero id cancels that goal
    /// (plus, with a stamp, those before it). The reply is correlated under
    /// `goal_id` — the zero id for the two broadcast forms. Returns the
    /// request's sequence id, which is what tells two pending requests about
    /// the SAME goal (or two broadcasts) apart when their replies come back
    /// ([`Self::try_recv_cancel_reply_seq`]).
    pub(crate) fn send_cancel_request_stamped(
        &mut self,
        goal_id: &GoalUuid,
        stamp_sec: i32,
        stamp_nanosec: u32,
    ) -> Result<i64, NodeError> {
        self.pending_cancel
            .can_send()
            .map_err(|_| NodeError::RequestInFlight)?;
        let mut writer =
            crate::tx_writer(&mut self.goal_buffer).map_err(|_| NodeError::BufferTooSmall)?;

        write_goal_id(&mut writer, goal_id)?;
        writer
            .write_i32(stamp_sec)
            .map_err(|_| NodeError::Serialization)?;
        writer
            .write_u32(stamp_nanosec)
            .map_err(|_| NodeError::Serialization)?;

        let req_len = writer.position();

        let seq = self
            .cancel_goal_client
            .send_request_raw(&self.goal_buffer[..req_len])
            .map_err(|_| NodeError::ServiceRequestFailed)?;
        let _ = self.pending_cancel.insert(seq, *goal_id);
        Ok(seq)
    }

    /// Send a get_result request.
    ///
    /// After calling, use `get_result_client` and `result_buffer` to construct
    /// a Promise for the result response.
    pub(crate) fn send_get_result_request(&mut self, goal_id: &GoalUuid) -> Result<(), NodeError> {
        self.pending_get_result
            .can_send()
            .map_err(|_| NodeError::RequestInFlight)?;
        let mut writer =
            crate::tx_writer(&mut self.goal_buffer).map_err(|_| NodeError::BufferTooSmall)?;

        write_goal_id(&mut writer, goal_id)?;

        let req_len = writer.position();

        let seq = self
            .get_result_client
            .send_request_raw(&self.goal_buffer[..req_len])
            .map_err(|_| NodeError::ServiceRequestFailed)?;
        let _ = self.pending_get_result.insert(seq, *goal_id);
        Ok(())
    }

    /// Phase 122.3.c.6.e — register a `Waker` that fires when the
    /// send_goal RPC reply lands.
    pub(crate) fn register_goal_response_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ClientTrait;
        self.send_goal_client.register_waker(waker)
    }

    /// Phase 122.3.c.6.e — register a `Waker` for cancel-RPC replies.
    pub(crate) fn register_cancel_response_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ClientTrait;
        self.cancel_goal_client.register_waker(waker)
    }

    /// Phase 122.3.c.6.e — register a `Waker` for get_result replies.
    pub(crate) fn register_result_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::ClientTrait;
        self.get_result_client.register_waker(waker)
    }

    /// Phase 122.3.c.6.e — register a `Waker` for feedback messages.
    pub(crate) fn register_feedback_waker(&self, waker: &core::task::Waker) -> bool {
        use nros_rmw::Subscription;
        self.feedback_subscriber.register_waker(waker)
    }

    /// Phase 122.3.c.6.c — poll for a cancel reply (non-blocking,
    /// raw bytes). Returns `Ok(Some(len))` when a reply landed; the
    /// CDR payload is in `result_buffer_ref()[..len]`. Reply layout
    /// is action_msgs/srv/CancelGoal_Response wire CDR.
    pub(crate) fn try_recv_cancel_reply(&mut self) -> Result<Option<usize>, NodeError> {
        Ok(self.try_recv_cancel_reply_for()?.map(|(len, _goal)| len))
    }

    /// Issue 2009 — [`Self::try_recv_cancel_reply`] with the goal the reply is ABOUT: the
    /// goal of the request whose sequence id it names. A reply naming no
    /// pending request is dropped (it answers an abandoned request).
    pub(crate) fn try_recv_cancel_reply_for(
        &mut self,
    ) -> Result<Option<(usize, GoalUuid)>, NodeError> {
        Ok(self
            .try_recv_cancel_reply_seq()?
            .map(|(len, _seq, goal)| (len, goal)))
    }

    /// Issue 2027 — [`Self::try_recv_cancel_reply_for`] with the sequence id
    /// of the request the reply answers too ([`nros_rmw::SEQUENCE_ID_UNKNOWN`]
    /// from a backend that assigns none — it then holds one cancel in flight).
    pub(crate) fn try_recv_cancel_reply_seq(
        &mut self,
    ) -> Result<Option<(usize, i64, GoalUuid)>, NodeError> {
        // Phase 120: NoData == steady-state polling; map to Ok(None).
        match nros_rmw::take_correlated(
            &mut self.cancel_goal_client,
            &mut self.result_buffer,
            &mut self.pending_cancel,
        ) {
            Ok(opt) => Ok(opt),
            Err(TransportError::NoData) => Ok(None),
            Err(_) => Err(NodeError::Transport(TransportError::DeserializationError)),
        }
    }

    /// Poll for a get_result reply (non-blocking, raw bytes).
    ///
    /// Returns `Ok(Some(total_len))` if a reply arrived (data in result buffer),
    /// `Ok(None)` if no reply yet.
    ///
    /// After receiving, use [`result_buffer_ref()`](Self::result_buffer_ref)
    /// to access the raw CDR data. The layout is: CDR header (4) + status
    /// byte (1) + result data.
    pub(crate) fn try_recv_get_result_reply(&mut self) -> Result<Option<usize>, NodeError> {
        Ok(self
            .try_recv_get_result_reply_for()?
            .map(|(len, _goal)| len))
    }

    /// Issue 2009 — [`Self::try_recv_get_result_reply`] with the goal the reply is ABOUT: the
    /// goal of the request whose sequence id it names. A reply naming no
    /// pending request is dropped (it answers an abandoned request).
    pub(crate) fn try_recv_get_result_reply_for(
        &mut self,
    ) -> Result<Option<(usize, GoalUuid)>, NodeError> {
        // Phase 120: NoData == steady-state polling; map to Ok(None).
        match nros_rmw::take_correlated(
            &mut self.get_result_client,
            &mut self.result_buffer,
            &mut self.pending_get_result,
        ) {
            Ok(opt) => Ok(opt.map(|(len, _seq, goal)| (len, goal))),
            Err(TransportError::NoData) => Ok(None),
            Err(_) => Err(NodeError::Transport(TransportError::DeserializationError)),
        }
    }

    /// Poll for the send_goal acceptance reply (non-blocking, raw bytes).
    ///
    /// Returns `Ok(Some(total_len))` if a reply arrived (data in result buffer),
    /// `Ok(None)` if no reply yet.
    ///
    /// The reply CDR contains: header (4) + accepted (u8) + stamp (i32 + u32).
    pub(crate) fn try_recv_send_goal_reply(&mut self) -> Result<Option<usize>, NodeError> {
        Ok(self.try_recv_send_goal_reply_for()?.map(|(len, _goal)| len))
    }

    /// Issue 2009 — [`Self::try_recv_send_goal_reply`] with the goal the reply is ABOUT: the
    /// goal of the request whose sequence id it names. A reply naming no
    /// pending request is dropped (it answers an abandoned request).
    pub(crate) fn try_recv_send_goal_reply_for(
        &mut self,
    ) -> Result<Option<(usize, GoalUuid)>, NodeError> {
        // Phase 120: NoData == steady-state polling; map to Ok(None).
        match nros_rmw::take_correlated(
            &mut self.send_goal_client,
            &mut self.result_buffer,
            &mut self.pending_send_goal,
        ) {
            Ok(opt) => Ok(opt.map(|(len, _seq, goal)| (len, goal))),
            Err(TransportError::NoData) => Ok(None),
            Err(_) => Err(NodeError::Transport(TransportError::DeserializationError)),
        }
    }

    /// Issue 2027 — forget the oldest pending `send_goal` request for
    /// `goal_id`: its slot (one of
    /// [`MAX_CONCURRENT_GOALS`](crate::limits::MAX_CONCURRENT_GOALS)) is free
    /// for the next goal, and its reply, if it still comes, is dropped. For a
    /// binding whose last owner of that request let go before the reply came
    /// (a dropped C++ future). `true` if one was pending.
    pub(crate) fn forget_send_goal(&mut self, goal_id: &GoalUuid) -> bool {
        self.pending_send_goal.remove_key(goal_id)
    }

    /// Issue 2027 — [`Self::forget_send_goal`] for a `get_result` request.
    pub(crate) fn forget_get_result(&mut self, goal_id: &GoalUuid) -> bool {
        self.pending_get_result.remove_key(goal_id)
    }

    /// Issue 2027 — [`Self::forget_send_goal`] for a `cancel_goal` request
    /// (the zero id names a cancel-all / cancel-before request).
    pub(crate) fn forget_cancel(&mut self, goal_id: &GoalUuid) -> bool {
        self.pending_cancel.remove_key(goal_id)
    }

    /// Read-only access to the result buffer (after polling a reply).
    pub(crate) fn result_buffer_ref(&self) -> &[u8] {
        &self.result_buffer
    }

    /// Read-only access to the feedback buffer (after receiving feedback).
    pub(crate) fn feedback_buffer_ref(&self) -> &[u8] {
        &self.feedback_buffer
    }

    /// Get the current goal counter (used to reconstruct the last goal ID).
    pub(crate) fn goal_counter(&self) -> u64 {
        self.goal_counter
    }
}
