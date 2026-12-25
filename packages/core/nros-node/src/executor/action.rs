//! Action server and client registration on the executor and handle types.

use core::marker::PhantomData;

use nros_core::RosAction;
use nros_rmw::{ActionEndpointHashes, ActionInfo, QoSProfile, ServiceInfo, Session, TopicInfo};

#[allow(unused_imports)]
use crate::rmw_type_registry::{MessageForRmw, register_type};

use super::{
    action_core::{ActionClientCore, ActionServerCore, RawActiveGoal},
    arena::{
        ActionClientCallbackEntry, ActionClientRawArenaEntry, ActionServerArenaEntry,
        ActionServerRawArenaEntry, BufferStrategy, CallbackMeta, EntryKind, TraceName,
        action_client_callback_try_process, action_client_raw_try_process,
        action_server_raw_try_process, action_server_try_process, always_ready,
        as_active_goal_count, as_complete_goal, as_expire_goals, as_for_each_active_goal,
        as_goal_exists, as_publish_feedback, as_raw_active_goal_count, as_raw_complete_goal,
        as_raw_expire_goals, as_raw_for_each_active_goal, as_raw_goal_exists,
        as_raw_publish_feedback, as_raw_set_goal_status, as_set_goal_status, buffered_region_size,
        drop_entry, no_pre_sample,
    },
    handles::{ActionServer, ActiveGoal},
    spin::Executor,
    spsc_ring::SpscRing,
    triple_buffer::TripleBuffer,
    types::{
        HandleId, InvocationMode, NodeError, RawAcceptedCallback, RawCancelCallback,
        RawCancelResponseCallback, RawFeedbackCallback, RawGoalCallback, RawGoalResponseCallback,
        RawResultCallback,
    },
};

/// How many zenoh queryables ONE action server costs.
///
/// An action is three services on the wire (`send_goal`, `cancel_goal`,
/// `get_result`; the feedback and status channels are topics, not queryables),
/// so a launch file declaring one action server is declaring THREE entries in
/// the backend's queryable table. A consumer sizing that table from a model
/// must multiply, and this is the multiplier.
///
/// Defined here rather than in the consumer for the reason measured before:
/// a count restated where it cannot be derived drifts from the code that
/// decides it. `check-infra-queryable-counts` ties this to the distinct
/// `create_service` calls below, so adding a fourth action channel fails the
/// gate instead of silently under-sizing every image that declares an action.
pub const ACTION_SERVER_QUERYABLES: usize = 3;

/// Publishers an action SERVER creates, per action, beyond anything the author
/// declares: the feedback topic and the status topic (`create_publisher` calls
/// below). A consumer sizing the backend's publisher table from a declaration
/// must add these, because an `ENTITIES action_server:...` spec declares ONE
/// entity and costs two publisher slots.
///
/// Same rule as [`ACTION_SERVER_QUERYABLES`], and defined for the same reason:
/// the number lives next to the calls that decide it, so it cannot drift from
/// them without failing the gate that ties the two together.
pub const ACTION_SERVER_PUBLISHERS: usize = 2;

/// Subscriptions an action CLIENT creates, per action: the feedback topic.
/// Status is polled through the result client rather than subscribed, so this
/// is one and not two -- check the `create_subscription` calls below before
/// changing it, not this comment.
///
/// The same under-sizing hazard as the two above: `ENTITIES action_client:...`
/// is one declared entity and one subscriber slot that nothing else accounts
/// for.
pub const ACTION_CLIENT_SUBSCRIPTIONS: usize = 1;

/// Service CLIENTS an action CLIENT creates, per action: `send_goal`,
/// `cancel_goal` and `get_result` (the `create_client` calls below).
///
/// The liveliness pool needs it. Every service client the session
/// opens declares one liveliness token (`create_client` in the zenoh shim), so
/// an `action_client` spec is one declared entity and THREE tokens; a pool
/// sized from the raw count is short for every image with an action client.
/// Held to the distinct `create_client(&<name>_info` channels by
/// `check-infra-queryable-counts`, same rule as the three above.
pub const ACTION_CLIENT_SERVICE_CLIENTS: usize = 3;

// ============================================================================
// Raw action registration specs
// ============================================================================

/// Inputs for raw (untyped) action-server registration.
///
/// Collapses the runtime arguments shared by the
/// `register_action_server_raw*` family. Buffer sizes / max-goals stay
/// as const-generic turbofish parameters on the registration methods.
pub struct RawActionServerSpec<'a> {
    /// `None` registers on the executor's own node; `Some(id)` routes
    /// the server's 5 underlying handles (send_goal / cancel_goal /
    /// get_result servers + feedback / status publishers) through the
    /// named Node's session.
    pub node_id: Option<super::node_record::NodeId>,
    pub action_name: &'a str,
    pub type_name: &'a str,
    /// The ACTION's own hash; feeds `ActionInfo` only. The endpoints are keyed
    /// on [`hashes`](Self::hashes).
    pub type_hash: &'a str,
    /// The hash each of the five endpoints is keyed on.
    pub hashes: ActionEndpointHashes<'a>,
    /// QoS for the action's three underlying service servers (send_goal
    /// / cancel_goal / get_result). The feedback + status
    /// publishers keep their own profiles. Use
    /// [`QoSProfile::services_default`] for the rclc-compatible default.
    pub qos: QoSProfile,
    pub goal_callback: RawGoalCallback,
    pub cancel_callback: RawCancelCallback,
    pub accepted_callback: Option<RawAcceptedCallback>,
    /// The reply to a `get_result` for a goal this server does not know.
    /// Required: an empty reply is a status no ROS client can decode.
    pub default_response: super::types::RawDefaultResponse,
    pub context: *mut core::ffi::c_void,
}

/// Inputs for raw (untyped) action-client registration.
///
/// Collapses the runtime arguments shared by the
/// `register_action_client_raw*` family. Buffer sizes stay as
/// const-generic turbofish parameters on the registration methods.
pub struct RawActionClientSpec<'a> {
    /// `None` registers on the executor's own node; `Some(id)` routes
    /// the client's 4 underlying handles (send_goal / cancel_goal /
    /// get_result service clients + feedback subscriber) through the
    /// named Node's session.
    pub node_id: Option<super::node_record::NodeId>,
    pub action_name: &'a str,
    pub type_name: &'a str,
    /// The ACTION's own hash; feeds `ActionInfo` only. The endpoints are keyed
    /// on [`hashes`](Self::hashes).
    pub type_hash: &'a str,
    /// The hash each endpoint a client uses is keyed on.
    pub hashes: ActionEndpointHashes<'a>,
    pub goal_response_callback: Option<RawGoalResponseCallback>,
    pub feedback_callback: Option<RawFeedbackCallback>,
    pub result_callback: Option<RawResultCallback>,
    /// `Some` makes the executor take this client's cancel
    /// replies and deliver them here. `None` leaves them for the caller's own
    /// reader. See [`RawCancelResponseCallback`].
    pub cancel_response_callback: Option<RawCancelResponseCallback>,
    /// `true` makes the executor send this client's `get_result` request
    /// itself, when and only when a goal's response says ACCEPTED.
    ///
    /// A result asked for before that can be answered for a goal the server
    /// never saw: a server answers a `get_result` for an unknown goal at once,
    /// with status UNKNOWN and the type's default result. On a backend that
    /// sends blind (XRCE, whose Agent matches a writer to its reader
    /// asynchronously) the goal can be lost while the `get_result` sent just
    /// after it arrives, so the client was handed an empty result for a goal
    /// that never ran. `false` leaves the request to the caller (the C and C++
    /// clients ask after their own goal-response handling).
    ///
    /// With this set, a REJECTED goal is reported to
    /// [`result_callback`](Self::result_callback) once, with status
    /// `Unknown` and no payload (a reply from a server always carries at
    /// least its CDR header), so a client that registered no goal-response
    /// callback still learns that its goal will never have a result.
    pub request_result_on_accept: bool,
    pub context: *mut core::ffi::c_void,
}

// ============================================================================
// Action server registration
// ============================================================================

impl<'s> Executor<'s> {
    /// Register an action server with goal/cancel callbacks.
    ///
    /// The executor automatically dispatches:
    /// - Goal acceptance via `goal_callback`
    /// - Cancel requests via `cancel_callback`
    /// - Result serving for completed goals
    ///
    /// Use the returned [`ActionServerHandle`] to publish feedback and complete goals.
    ///
    /// Uses default buffer sizes and max 4 concurrent goals.
    pub fn register_action_server<A, GoalF, CancelF>(
        &mut self,
        action_name: &str,
        goal_callback: GoalF,
        cancel_callback: CancelF,
    ) -> Result<ActionServerHandle<A>, NodeError>
    where
        A: RosAction + 'static,
        A::Goal: Clone + MessageForRmw,
        A::Result: Clone + Default + MessageForRmw,
        A::Feedback: MessageForRmw,
        A::SendGoalRequest: MessageForRmw,
        A::SendGoalResponse: MessageForRmw,
        A::GetResultRequest: MessageForRmw,
        A::GetResultResponse: MessageForRmw,
        A::FeedbackMessage: MessageForRmw,
        GoalF: FnMut(&nros_core::GoalUuid, &A::Goal) -> nros_core::GoalResponse + 'static,
        CancelF: FnMut(&nros_core::GoalUuid, nros_core::GoalStatusCode) -> nros_core::CancelResponse
            + 'static,
    {
        self.register_action_server_sized::<A, GoalF, CancelF, { crate::config::DEFAULT_RX_BUF_SIZE }, { crate::config::DEFAULT_RX_BUF_SIZE }, { crate::config::DEFAULT_RX_BUF_SIZE }, 4>(
            action_name,
            goal_callback,
            cancel_callback,
        )
    }

    /// Register an action server with custom buffer sizes.
    pub fn register_action_server_sized<
        A,
        GoalF,
        CancelF,
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
        const MAX_GOALS: usize,
    >(
        &mut self,
        action_name: &str,
        goal_callback: GoalF,
        cancel_callback: CancelF,
    ) -> Result<ActionServerHandle<A>, NodeError>
    where
        A: RosAction + 'static,
        A::Goal: Clone + MessageForRmw,
        A::Result: Clone + Default + MessageForRmw,
        A::Feedback: MessageForRmw,
        A::SendGoalRequest: MessageForRmw,
        A::SendGoalResponse: MessageForRmw,
        A::GetResultRequest: MessageForRmw,
        A::GetResultResponse: MessageForRmw,
        A::FeedbackMessage: MessageForRmw,
        GoalF: FnMut(&nros_core::GoalUuid, &A::Goal) -> nros_core::GoalResponse + 'static,
        CancelF: FnMut(&nros_core::GoalUuid, nros_core::GoalStatusCode) -> nros_core::CancelResponse
            + 'static,
    {
        // Phase 212.K.7.6.b + K.7.7.c — under `rmw-cyclonedds`, register
        // the user-facing message types AND the five action-protocol
        // envelope types with the cyclonedds runtime registry before
        // creating the underlying service / topic entities. No-op for
        // other RMWs. See `Node::create_action_server_sized` for the
        // detailed rationale.
        register_type::<A::Goal>()?;
        register_type::<A::Result>()?;
        register_type::<A::Feedback>()?;
        register_type::<A::SendGoalRequest>()?;
        register_type::<A::SendGoalResponse>()?;
        register_type::<A::GetResultRequest>()?;
        register_type::<A::GetResultResponse>()?;
        register_type::<A::FeedbackMessage>()?;
        // Phase 244 E3 (RFC-0044) — register the fixed `action_msgs` protocol
        // types (CancelGoal_{Request,Response}, GoalStatusArray) the cancel /
        // status plumbing serializes. The generated `impl RosAction` overrides
        // this (default = no-op); previously every example hand-registered these
        // three under `#[cfg(feature = "rmw-cyclonedds")]`.
        A::register_protocol_types().map_err(|()| NodeError::ActionCreationFailed)?;
        type Entry<
            A,
            GoalF,
            CancelF,
            const GB: usize,
            const RB: usize,
            const FB: usize,
            const MG: usize,
        > = ActionServerArenaEntry<A, GoalF, CancelF, GB, RB, FB, MG>;

        let slot = self.next_entry_slot()?;

        // Create the action server entities (same logic as Node::create_action_server_sized)
        let action_info = ActionInfo::new(action_name, A::ACTION_NAME, A::ACTION_HASH);

        // ROS 2 matches the action's send_goal / get_result services by their
        // per-channel service types (`<Action>_SendGoal` / `<Action>_GetResult`)
        // and the feedback topic by `<Action>_FeedbackMessage` — not the bare
        // action type. Pass those so a real `rcl_action` peer discovers us.
        let send_goal_type = super::action_core::action_service_base_type(
            <A::SendGoalRequest as nros_core::RosMessage>::TYPE_NAME,
            A::ACTION_NAME,
        );
        let get_result_type = super::action_core::action_service_base_type(
            <A::GetResultRequest as nros_core::RosMessage>::TYPE_NAME,
            A::ACTION_NAME,
        );
        let feedback_type = <A::FeedbackMessage as nros_core::RosMessage>::TYPE_NAME;

        let send_goal_keyexpr: heapless::String<256> = action_info.send_goal_key();
        let send_goal_info = ServiceInfo::new(
            &send_goal_keyexpr,
            send_goal_type,
            A::SEND_GOAL_SERVICE_HASH,
        )
        .with_runtime_created(true)
        .with_domain(self.domain_id);
        let send_goal_server = self
            .session
            .create_service(&send_goal_info, QoSProfile::services_default())
            .map_err(NodeError::Transport)?;

        let cancel_goal_keyexpr: heapless::String<256> = action_info.cancel_goal_key();
        let cancel_goal_info = ServiceInfo::new(
            &cancel_goal_keyexpr,
            "action_msgs::srv::dds_::CancelGoal_",
            A::CANCEL_GOAL_SERVICE_HASH,
        )
        .with_runtime_created(true)
        .with_domain(self.domain_id);
        let cancel_goal_server = self
            .session
            .create_service(&cancel_goal_info, QoSProfile::services_default())
            .map_err(NodeError::Transport)?;

        let get_result_keyexpr: heapless::String<256> = action_info.get_result_key();
        let get_result_info = ServiceInfo::new(
            &get_result_keyexpr,
            get_result_type,
            A::GET_RESULT_SERVICE_HASH,
        )
        .with_runtime_created(true)
        .with_domain(self.domain_id);
        let get_result_server = self
            .session
            .create_service(&get_result_info, QoSProfile::services_default())
            .map_err(NodeError::Transport)?;

        let feedback_keyexpr: heapless::String<256> = action_info.feedback_key();
        let feedback_topic = TopicInfo::new(
            &feedback_keyexpr,
            feedback_type,
            <A::FeedbackMessage as nros_core::RosMessage>::TYPE_HASH,
        )
        .with_runtime_created(true)
        .with_domain(self.domain_id);
        let feedback_publisher = self
            .session
            .create_publisher(&feedback_topic, QoSProfile::QOS_PROFILE_DEFAULT)
            .map_err(NodeError::Transport)?;

        let status_keyexpr: heapless::String<256> = action_info.status_key();
        let status_topic = TopicInfo::new(
            &status_keyexpr,
            "action_msgs::msg::dds_::GoalStatusArray_",
            A::STATUS_MESSAGE_HASH,
        )
        .with_runtime_created(true)
        .with_domain(self.domain_id);
        let status_publisher = self
            .session
            .create_publisher(&status_topic, QoSProfile::QOS_PROFILE_ACTION_STATUS_DEFAULT)
            .map_err(NodeError::Transport)?;

        let server = ActionServer {
            core: super::action_core::ActionServerCore {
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
                cancel_buffer: [0u8; 256],
            },
            typed_goals: heapless::Vec::new(),
            completed_goals: heapless::Vec::new(),
        };

        let offset = self
            .arena_alloc::<Entry<A, GoalF, CancelF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>>(
            )?;

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset)
                as *mut Entry<A, GoalF, CancelF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    server,
                    goal_callback,
                    cancel_callback,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ActionServer,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            try_process: action_server_try_process::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            drop_fn: drop_entry::<
                Entry<A, GoalF, CancelF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>,
            >,
        };
        self.emplace_entry(slot, meta, TraceName::Text(action_name));
        // SAFETY: the entry was written at `offset` above and is `slot`'s.
        unsafe {
            self.arm_entry_wake::<
                Entry<A, GoalF, CancelF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>,
            >(slot, offset, |e, w| e.server.core.register_waker(w));
        }

        Ok(ActionServerHandle {
            entry_index: slot,
            publish_feedback_fn: as_publish_feedback::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            complete_goal_fn: as_complete_goal::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            set_goal_status_fn: as_set_goal_status::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            active_goal_count_fn: as_active_goal_count::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            goal_exists_fn: as_goal_exists::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            expire_goals_fn: as_expire_goals::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            for_each_active_goal_fn: as_for_each_active_goal::<
                A,
                GoalF,
                CancelF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            _phantom: PhantomData,
        })
    }
}

// ============================================================================
// Handle types for arena-registered action server
// ============================================================================

/// Handle to an action server registered in the executor's arena.
///
/// Returned by [`Executor::register_action_server()`]. Provides methods
/// to interact with the server (publish feedback, complete goals) while the
/// executor automatically handles goal acceptance, cancel requests, and
/// result serving during [`spin_once()`](Executor::spin_once).
#[allow(clippy::type_complexity)]
pub struct ActionServerHandle<A: RosAction> {
    pub(crate) entry_index: usize,
    publish_feedback_fn:
        unsafe fn(*mut u8, &nros_core::GoalUuid, &A::Feedback) -> Result<(), NodeError>,
    complete_goal_fn: unsafe fn(
        *mut u8,
        &nros_core::GoalUuid,
        nros_core::GoalStatusCode,
        A::Result,
    ) -> Result<(), NodeError>,
    set_goal_status_fn: unsafe fn(*mut u8, &nros_core::GoalUuid, nros_core::GoalStatusCode),
    active_goal_count_fn: unsafe fn(*const u8) -> usize,
    goal_exists_fn: unsafe fn(*const u8, &nros_core::GoalUuid) -> bool,
    expire_goals_fn: unsafe fn(*mut u8) -> usize,
    for_each_active_goal_fn: unsafe fn(*const u8, &mut dyn FnMut(&ActiveGoal<A>)),
    _phantom: PhantomData<A>,
}

impl<A: RosAction> Clone for ActionServerHandle<A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A: RosAction> Copy for ActionServerHandle<A> {}

impl<A: RosAction> ActionServerHandle<A> {
    /// Get the [`HandleId`] for this action server.
    ///
    /// Used with `Trigger::One` or `HandleSet` for trigger configuration.
    pub fn handle_id(&self) -> HandleId {
        HandleId::for_owned_slot(self.entry_index)
    }

    /// Publish feedback for an active goal.
    ///
    /// Serialises the feedback message and sends it to all clients
    /// monitoring this goal. Returns an error if the handle slot has
    /// been removed from the executor.
    pub fn publish_feedback(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        feedback: &A::Feedback,
    ) -> Result<(), NodeError> {
        let meta = executor.entries[self.entry_index]
            .as_ref()
            .ok_or(NodeError::BufferTooSmall)?;
        let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let data_ptr = arena_ptr.add(meta.offset);
            (self.publish_feedback_fn)(data_ptr, goal_id, feedback)
        }
    }

    /// Complete a goal with a terminal status and result payload.
    ///
    /// The goal is moved from the active set to the completed-results
    /// slab. Clients waiting on a result will receive the response.
    /// `status` should be one of `Succeeded`, `Aborted`, or `Canceled`.
    ///
    /// # Errors
    ///
    /// `NodeError::BufferTooSmall` when the handle slot has been removed from
    /// the executor, or when the serialized result exceeds the server's
    /// `RESULT_BUF` and so cannot be retained for a later `get_result` (issue
    /// 0796 — this used to return `()` and swallow both).
    /// Terminate `goal_id` as SUCCEEDED.
    ///
    /// The three terminal verbs (`succeed` / `abort` / `canceled`) name the
    /// ACTION SPEC's terminal states, which is also what rclcpp_action's
    /// `ServerGoalHandle` spells them: `succeed(result)`, `abort(result)`,
    /// `canceled(result)` — and, since the rename, what C
    /// (`rclc_action_canceled`) and C++ (`ActionServer<A>::canceled`) spell
    /// them too. They take the goal ID rather than hanging off a
    /// handle because a goal here lives in a fixed-capacity arena and is named
    /// by its UUID — see the `divergence` row for why neither client library's
    /// ownership model is available without an allocator.
    ///
    /// `complete_goal` remains the general form for a status computed at
    /// runtime.
    pub fn succeed(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        result: A::Result,
    ) -> Result<(), NodeError> {
        self.complete_goal(
            executor,
            goal_id,
            nros_core::GoalStatusCode::Succeeded,
            result,
        )
    }

    /// Terminate `goal_id` as ABORTED. See [`Self::succeed`].
    pub fn abort(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        result: A::Result,
    ) -> Result<(), NodeError> {
        self.complete_goal(
            executor,
            goal_id,
            nros_core::GoalStatusCode::Aborted,
            result,
        )
    }

    /// Terminate `goal_id` as CANCELED. See [`Self::succeed`].
    ///
    /// This was `cancel`, and the argument for that spelling
    /// lived on the `cancel` alias that has since been retired. It loses to the
    /// drop-in claim: C spells it
    /// `rclc_action_canceled`, rclcpp_action spells it
    /// `ServerGoalHandle::canceled`, and Rust was the only one of the three
    /// disagreeing — over a naming preference with no platform reason behind
    /// it (the adoption rule: a rename is cheap, a surface our own languages disagree
    /// about is not).
    pub fn canceled(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        result: A::Result,
    ) -> Result<(), NodeError> {
        self.complete_goal(
            executor,
            goal_id,
            nros_core::GoalStatusCode::Canceled,
            result,
        )
    }

    pub fn complete_goal(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        status: nros_core::GoalStatusCode,
        result: A::Result,
    ) -> Result<(), NodeError> {
        let meta = executor.entries[self.entry_index]
            .as_ref()
            .ok_or(NodeError::BufferTooSmall)?;
        let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let data_ptr = arena_ptr.add(meta.offset);
            (self.complete_goal_fn)(data_ptr, goal_id, status, result)
        }
    }

    /// Update a goal's status without completing it.
    ///
    /// Use this to transition a goal to `Executing` or `Canceling`
    /// while it is still active. To finish a goal, use [`complete_goal`](Self::complete_goal).
    pub fn set_goal_status(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        status: nros_core::GoalStatusCode,
    ) {
        if let Some(meta) = executor.entries[self.entry_index].as_ref() {
            let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
            unsafe {
                let data_ptr = arena_ptr.add(meta.offset);
                (self.set_goal_status_fn)(data_ptr, goal_id, status);
            }
        }
    }

    /// Get the number of currently active goals.
    ///
    /// Returns 0 if the action server handle has been removed from the executor.
    pub fn active_goal_count(&self, executor: &Executor) -> usize {
        match executor.entries[self.entry_index].as_ref() {
            Some(meta) => {
                let arena_ptr = executor.arena.as_ptr() as *const u8;
                unsafe {
                    let data_ptr = arena_ptr.add(meta.offset);
                    (self.active_goal_count_fn)(data_ptr)
                }
            }
            None => 0,
        }
    }

    /// Is `goal_id` a goal this server still knows about?
    ///
    /// rcl's `rcl_action_server_goal_exists`, and the Rust half of the ledger
    /// row `c:action_server_goal_exists`. TRUE while the goal is active AND
    /// while its completed result is still retained, which is a strictly wider
    /// window than `goal_status` reports — see
    /// [`ActionServerCore::goal_exists`](crate::executor::ffi::ActionServerCoreFfi::goal_exists).
    ///
    /// Returns `false` if the handle slot has been removed from the executor,
    /// which is the same answer a caller wants there: nothing on this server
    /// knows the goal any more.
    pub fn goal_exists(&self, executor: &Executor, goal_id: &nros_core::GoalUuid) -> bool {
        match executor.entries[self.entry_index].as_ref() {
            Some(meta) => {
                let arena_ptr = executor.arena.as_ptr() as *const u8;
                unsafe {
                    let data_ptr = arena_ptr.add(meta.offset);
                    (self.goal_exists_fn)(data_ptr, goal_id)
                }
            }
            None => false,
        }
    }

    /// Eagerly reclaim every completed result whose `get_result` reply has
    /// already been sent — ledger row `c:action_expire_goals`.
    ///
    /// Returns the number of entries reclaimed. rcl's `rcl_action_expire_goals`
    /// is the same capability under a CLOCK: it reclaims goals whose
    /// `result_timeout` has elapsed and reports which. Ours has no clock — the
    /// `no_std` core takes no time source — so the trigger is the
    /// caller, and reclamation is otherwise on demand inside `complete_goal`.
    /// Calling this is OPTIONAL; a server that never does still runs forever.
    pub fn expire_goals(&self, executor: &mut Executor) -> usize {
        match executor.entries[self.entry_index].as_ref() {
            Some(meta) => {
                let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
                unsafe {
                    let data_ptr = arena_ptr.add(meta.offset);
                    (self.expire_goals_fn)(data_ptr)
                }
            }
            None => 0,
        }
    }

    /// Iterate over all currently active goals.
    ///
    /// Calls `f` for each goal that has been accepted but not yet
    /// completed. Useful for monitoring progress or canceling stale goals.
    pub fn for_each_active_goal(&self, executor: &Executor, mut f: impl FnMut(&ActiveGoal<A>)) {
        if let Some(meta) = executor.entries[self.entry_index].as_ref() {
            let arena_ptr = executor.arena.as_ptr() as *const u8;
            unsafe {
                let data_ptr = arena_ptr.add(meta.offset);
                (self.for_each_active_goal_fn)(data_ptr, &mut f);
            }
        }
    }
}

// ============================================================================
// Raw (untyped) action server registration
// ============================================================================

impl<'s> Executor<'s> {
    /// Register a raw action server with raw-bytes callbacks.
    ///
    /// Unlike [`register_action_server()`](Executor::register_action_server), this does
    /// not require `RosAction` — the goal/cancel callbacks receive raw CDR
    /// bytes. This is used by the C API thin wrapper.
    ///
    /// `type_name` and `type_hash` identify the action type for key expression
    /// construction and liveliness tokens.
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_action_server_raw(
        &mut self,
        spec: RawActionServerSpec<'_>,
    ) -> Result<ActionServerRawHandle, NodeError> {
        self.register_action_server_raw_sized::<{ crate::config::DEFAULT_RX_BUF_SIZE }, { crate::config::DEFAULT_RX_BUF_SIZE }, { crate::config::DEFAULT_RX_BUF_SIZE }, 4>(
            spec,
        )
    }

    /// Register a raw action server with custom buffer sizes.
    ///
    /// `spec.node_id` selects the target: `None` registers on the
    /// executor's own node, `Some(id)` routes the server's 5 underlying
    /// handles through the named Node's session.
    /// `spec.qos` applies to the action's three underlying service
    /// servers (send_goal / cancel_goal / get_result); the
    /// feedback + status publishers keep their own profiles.
    #[doc(hidden)]
    pub fn register_action_server_raw_sized<
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
        const MAX_GOALS: usize,
    >(
        &mut self,
        spec: RawActionServerSpec<'_>,
    ) -> Result<ActionServerRawHandle, NodeError> {
        let RawActionServerSpec {
            node_id,
            action_name,
            type_name,
            type_hash,
            hashes,
            qos,
            goal_callback,
            cancel_callback,
            accepted_callback,
            default_response,
            context,
        } = spec;

        type Entry<const GB: usize, const RB: usize, const FB: usize, const MG: usize> =
            ActionServerRawArenaEntry<GB, RB, FB, MG>;

        let slot = self.next_entry_slot()?;

        let action_info = ActionInfo::new(action_name, type_name, type_hash);
        // Issue 0656 — capture the domain BEFORE the session borrow below, for
        // the same reason `node_name`/`ns` are cloned here: the `&mut session`
        // in the create scope would otherwise conflict with `&self`.
        let domain_id = self.domain_id;
        let (node_name, ns, session_idx) = self.entity_identity(node_id)?;

        // #6561 -- the entry's region FIRST, then each endpoint created
        // and written into it in place, one per out-of-line call, as the
        // action client's are (issue 2968). Creating all five here and
        // handing them to the core by value kept five handles and their names
        // in this frame at once: 6,136 B on the mps2 bare-metal action image,
        // over the 4 KiB `max_frame` cap.
        //
        // Each endpoint carries the node's identity (`with_node_name`), so the
        // Zenoh shim declares a liveliness token for it; without one,
        // `wait_for_action_server` has nothing to find (commit ea5e80b4).
        let offset = self.arena_alloc::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>>()?;
        let ctx = ActionEndpointCtx {
            action_info: &action_info,
            type_name,
            hashes,
            ns: &ns,
            node_name: &node_name,
            domain_id,
            session_idx,
        };
        let core_offset = offset
            + core::mem::offset_of!(Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>, core);
        // SAFETY: `core_offset` is the `core` field of the entry region
        // `arena_alloc` just handed out for this type, so it is in bounds and
        // aligned for `ActionServerCore<..>`, and nothing else refers to the
        // region until `emplace_entry` below.
        if let Err(e) = unsafe {
            self.init_action_server_core_in_place::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>(
                core_offset,
                &ctx,
                qos,
            )
        } {
            self.abandon_pending_entry();
            return Err(e);
        }

        // Issue 2360 — the callbacks are written in place too.
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr =
                arena_ptr.add(offset) as *mut Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>;
            core::ptr::addr_of_mut!((*entry_ptr).goal_callback).write(goal_callback);
            core::ptr::addr_of_mut!((*entry_ptr).cancel_callback).write(cancel_callback);
            core::ptr::addr_of_mut!((*entry_ptr).accepted_callback).write(accepted_callback);
            core::ptr::addr_of_mut!((*entry_ptr).default_response).write(default_response);
            core::ptr::addr_of_mut!((*entry_ptr).context).write(context);
            // The entry's own fields, named with no `..`: a field added to it
            // fails here until it is written above.
            let Entry {
                core: _,
                goal_callback: _,
                cancel_callback: _,
                accepted_callback: _,
                default_response: _,
                context: _,
            } = &*entry_ptr;
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ActionServer,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            try_process: action_server_raw_try_process::<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            drop_fn: drop_entry::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(spec.action_name));
        // SAFETY: the core was built at `core_offset` above and is `slot`'s.
        unsafe {
            self.arm_entry_wake::<super::action_core::ActionServerCore<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >>(slot, core_offset, |c, w| c.register_waker(w));
        }
        self.apply_node_default_sched(slot, node_id, None);

        Ok(ActionServerRawHandle {
            entry_index: slot,
            publish_feedback_fn: as_raw_publish_feedback::<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            complete_goal_fn: as_raw_complete_goal::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>,
            set_goal_status_fn: as_raw_set_goal_status::<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            active_goal_count_fn: as_raw_active_goal_count::<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
            goal_exists_fn: as_raw_goal_exists::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>,
            expire_goals_fn: as_raw_expire_goals::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>,
            for_each_active_goal_fn: as_raw_for_each_active_goal::<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
                MAX_GOALS,
            >,
        })
    }
}

// ============================================================================
// Raw action server endpoints, written in place — #6561
// ============================================================================

/// #6561 -- a raw action server's five endpoints, in the order they are
/// created (and dropped in reverse when a later one fails).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActionServerEndpoint {
    SendGoal,
    CancelGoal,
    GetResult,
    Feedback,
    Status,
}

impl ActionServerEndpoint {
    pub(crate) const ALL: [Self; 5] = [
        Self::SendGoal,
        Self::CancelGoal,
        Self::GetResult,
        Self::Feedback,
        Self::Status,
    ];
}

/// issue 0870 — an endpoint's transport error is passed on, and logged with
/// the endpoint it came from, as the action client's are.
#[inline(never)]
fn action_server_endpoint_failed(what: &str, e: nros_rmw::TransportError) -> NodeError {
    nros_log::log_error!(
        nros_log::get_logger("nros_node"),
        "action server: {} failed: {:?}",
        what,
        e
    );
    NodeError::Transport(e)
}

impl<'s> Executor<'s> {
    /// #6561 -- the `ActionServerCore` at arena offset `core_offset`.
    ///
    /// # Safety
    ///
    /// `core_offset` must lie inside the arena, aligned for the core, as an
    /// offset from `init_action_server_core_in_place`'s caller contract is.
    unsafe fn action_server_core_ptr<
        const G: usize,
        const R: usize,
        const F: usize,
        const M: usize,
    >(
        &mut self,
        core_offset: usize,
    ) -> *mut ActionServerCore<G, R, F, M> {
        // SAFETY: the caller's contract keeps the offset inside the arena
        // slice, so `add` stays within one allocation.
        unsafe { (self.arena.as_mut_ptr() as *mut u8).add(core_offset) as *mut _ }
    }

    /// #6561 -- build a raw action server's core in place at
    /// `core_offset`: its state, then each endpoint in creation order. When
    /// one fails, the endpoints already written are dropped in reverse order
    /// and its error returned; the caller then gives the entry's region back
    /// ([`Self::abandon_pending_entry`]). On `Ok` the core is fully
    /// initialised. `qos` is the three services' profile; the feedback and
    /// status publishers keep their own.
    ///
    /// # Safety
    ///
    /// `core_offset` must be the `core` field of an arena region this
    /// registration allocated for an entry holding an
    /// `ActionServerCore<G, R, F, M>`, not yet emplaced, so in bounds,
    /// aligned, and referred to by nothing else.
    unsafe fn init_action_server_core_in_place<
        const G: usize,
        const R: usize,
        const F: usize,
        const M: usize,
    >(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
        qos: QoSProfile,
    ) -> Result<(), NodeError> {
        // SAFETY: the caller's contract makes the pointer valid and aligned
        // for writes of the core.
        unsafe {
            ActionServerCore::<G, R, F, M>::init_state_in_place(
                self.action_server_core_ptr::<G, R, F, M>(core_offset),
            );
        }
        for (written, which) in ActionServerEndpoint::ALL.into_iter().enumerate() {
            if let Err(e) =
                self.put_action_server_endpoint::<G, R, F, M>(core_offset, which, ctx, qos)
            {
                for done in ActionServerEndpoint::ALL[..written].iter().rev() {
                    // SAFETY: `done` precedes the failed endpoint, so its
                    // writer returned `Ok` and wrote the field; nothing has
                    // read, moved or dropped it since. The core is never
                    // dropped as a whole: its state is empty tables and
                    // zeroed buffers, which hold nothing, and the caller
                    // gives the region back without reading it.
                    unsafe { self.drop_action_server_endpoint::<G, R, F, M>(core_offset, *done) };
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// #6561 -- create one endpoint and write it into its field of the
    /// core at `core_offset`. One out-of-line writer per endpoint, as the
    /// action client's (issue 2968): the arms of a single function do not
    /// share stack slots, so each endpoint's names and handle live in its own
    /// frame, one endpoint at a time.
    ///
    /// On `Err` nothing was written. Callable only from
    /// [`Self::init_action_server_core_in_place`], whose contract covers
    /// `core_offset`.
    fn put_action_server_endpoint<
        const G: usize,
        const R: usize,
        const F: usize,
        const M: usize,
    >(
        &mut self,
        core_offset: usize,
        which: ActionServerEndpoint,
        ctx: &ActionEndpointCtx<'_>,
        qos: QoSProfile,
    ) -> Result<(), NodeError> {
        match which {
            ActionServerEndpoint::SendGoal => {
                self.put_as_send_goal::<G, R, F, M>(core_offset, ctx, qos)
            }
            ActionServerEndpoint::CancelGoal => {
                self.put_as_cancel_goal::<G, R, F, M>(core_offset, ctx, qos)
            }
            ActionServerEndpoint::GetResult => {
                self.put_as_get_result::<G, R, F, M>(core_offset, ctx, qos)
            }
            ActionServerEndpoint::Feedback => self.put_as_feedback::<G, R, F, M>(core_offset, ctx),
            ActionServerEndpoint::Status => self.put_as_status::<G, R, F, M>(core_offset, ctx),
        }
    }

    #[inline(never)]
    fn put_as_send_goal<const G: usize, const R: usize, const F: usize, const M: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
        qos: QoSProfile,
    ) -> Result<(), NodeError> {
        // phase-338 W3 — ROS 2 matches these by their PER-CHANNEL types, not
        // the bare action type; advertising the bare type left send_goal,
        // get_result and feedback undiscoverable, so every goal timed out.
        let ty: heapless::String<256> =
            super::action_core::action_channel_type(ctx.type_name, "SendGoal");
        let key: heapless::String<256> = ctx.action_info.send_goal_key();
        let info = ctx.service_info(&key, &ty, ctx.hashes.send_goal);
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_service(&info, qos)
            .map_err(|e| action_server_endpoint_failed("send_goal server", e))?;
        // SAFETY: `init_action_server_core_in_place`'s contract makes the core
        // pointer valid and aligned; the field is uninitialised (written once,
        // here), so `write` drops nothing.
        unsafe {
            let core = self.action_server_core_ptr::<G, R, F, M>(core_offset);
            core::ptr::addr_of_mut!((*core).send_goal_server).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_as_cancel_goal<const G: usize, const R: usize, const F: usize, const M: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
        qos: QoSProfile,
    ) -> Result<(), NodeError> {
        let key: heapless::String<256> = ctx.action_info.cancel_goal_key();
        let info = ctx.service_info(
            &key,
            "action_msgs::srv::dds_::CancelGoal_",
            ctx.hashes.cancel_goal,
        );
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_service(&info, qos)
            .map_err(|e| action_server_endpoint_failed("cancel_goal server", e))?;
        // SAFETY: as in `put_as_send_goal`.
        unsafe {
            let core = self.action_server_core_ptr::<G, R, F, M>(core_offset);
            core::ptr::addr_of_mut!((*core).cancel_goal_server).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_as_get_result<const G: usize, const R: usize, const F: usize, const M: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
        qos: QoSProfile,
    ) -> Result<(), NodeError> {
        let ty: heapless::String<256> =
            super::action_core::action_channel_type(ctx.type_name, "GetResult");
        let key: heapless::String<256> = ctx.action_info.get_result_key();
        let info = ctx.service_info(&key, &ty, ctx.hashes.get_result);
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_service(&info, qos)
            .map_err(|e| action_server_endpoint_failed("get_result server", e))?;
        // SAFETY: as in `put_as_send_goal`.
        unsafe {
            let core = self.action_server_core_ptr::<G, R, F, M>(core_offset);
            core::ptr::addr_of_mut!((*core).get_result_server).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_as_feedback<const G: usize, const R: usize, const F: usize, const M: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        let ty: heapless::String<256> =
            super::action_core::action_channel_type(ctx.type_name, "FeedbackMessage");
        let key: heapless::String<256> = ctx.action_info.feedback_key();
        let info = ctx.topic_info(&key, &ty, ctx.hashes.feedback);
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_publisher(&info, QoSProfile::QOS_PROFILE_DEFAULT)
            .map_err(|e| action_server_endpoint_failed("feedback publisher", e))?;
        // SAFETY: as in `put_as_send_goal`.
        unsafe {
            let core = self.action_server_core_ptr::<G, R, F, M>(core_offset);
            core::ptr::addr_of_mut!((*core).feedback_publisher).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_as_status<const G: usize, const R: usize, const F: usize, const M: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        let key: heapless::String<256> = ctx.action_info.status_key();
        let info = ctx.topic_info(
            &key,
            "action_msgs::msg::dds_::GoalStatusArray_",
            ctx.hashes.status,
        );
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_publisher(&info, QoSProfile::QOS_PROFILE_ACTION_STATUS_DEFAULT)
            .map_err(|e| action_server_endpoint_failed("status publisher", e))?;
        // SAFETY: as in `put_as_send_goal`.
        unsafe {
            let core = self.action_server_core_ptr::<G, R, F, M>(core_offset);
            core::ptr::addr_of_mut!((*core).status_publisher).write(h);
        }
        Ok(())
    }

    /// #6561 -- drop one endpoint written by
    /// [`Self::put_action_server_endpoint`], in place.
    ///
    /// # Safety
    ///
    /// `which`'s field of the core at `core_offset` must be initialised and
    /// not yet dropped; it is uninitialised on return.
    unsafe fn drop_action_server_endpoint<
        const G: usize,
        const R: usize,
        const F: usize,
        const M: usize,
    >(
        &mut self,
        core_offset: usize,
        which: ActionServerEndpoint,
    ) {
        use core::ptr::{addr_of_mut, drop_in_place};
        // SAFETY: the caller's contract -- the field is initialised and is
        // dropped exactly once, here.
        unsafe {
            let core = self.action_server_core_ptr::<G, R, F, M>(core_offset);
            match which {
                ActionServerEndpoint::SendGoal => {
                    drop_in_place(addr_of_mut!((*core).send_goal_server))
                }
                ActionServerEndpoint::CancelGoal => {
                    drop_in_place(addr_of_mut!((*core).cancel_goal_server))
                }
                ActionServerEndpoint::GetResult => {
                    drop_in_place(addr_of_mut!((*core).get_result_server))
                }
                ActionServerEndpoint::Feedback => {
                    drop_in_place(addr_of_mut!((*core).feedback_publisher))
                }
                ActionServerEndpoint::Status => {
                    drop_in_place(addr_of_mut!((*core).status_publisher))
                }
            }
        }
    }
}

// ============================================================================
// Detaching a raw action entry from the storage that owns it — issue 1496
// ============================================================================

/// The `goal_callback` a DETACHED raw action server entry carries.
///
/// Issue 1496 — a DETACHED entry is not a released one: detaching leaves the
/// action server's five RMW entities advertised after the object that
/// registered them is gone, so a `send_goal` query still reaches its entry.
/// (`release_action_server_raw`, resolution 2, is what removes them.)
/// What must not survive is the DISPATCH: the registered `context` is the
/// address of the owner's storage (for the C++ sched task, the `storage_` member of
/// a destroyed `rclcpp_action::Server<A>`), so calling the real trampoline
/// after destruction reads freed memory.
///
/// This stub ignores `context` entirely and rejects. A late goal therefore
/// gets a well-formed REJECT reply instead of a dispatch into whatever now
/// occupies the owner's storage.
unsafe extern "C" fn detached_goal_callback(
    _goal_id: *const nros_core::GoalUuid,
    _goal_data: *const u8,
    _goal_len: usize,
    _context: *mut core::ffi::c_void,
) -> nros_core::GoalResponse {
    nros_core::GoalResponse::Reject
}

/// The `cancel_callback` a DETACHED raw action server entry carries.
///
/// ACCEPTS, where [`detached_goal_callback`] rejects, and the asymmetry is
/// deliberate: accepting a cancel runs entirely inside the arena's own
/// `ActionServerCore` (it moves the goal to `Canceled` and replies), touching
/// no user state, so a client holding a goal accepted before the server was
/// destroyed learns that the goal ended instead of waiting for a result nobody
/// will ever complete. Rejecting would leave it hanging on a server that
/// cannot answer. This is also what the C++ sched task already does for a server
/// with no cancel callback installed (`cancel_callback_trampoline`).
unsafe extern "C" fn detached_cancel_callback(
    _goal_id: *const nros_core::GoalUuid,
    _status: nros_core::GoalStatusCode,
    _context: *mut core::ffi::c_void,
) -> nros_core::CancelResponse {
    nros_core::CancelResponse::Accept
}

impl<'s> Executor<'s> {
    /// Detach a raw action SERVER's arena entry from its owner's storage —
    /// issue 1496.
    ///
    /// This is not a release and does not pretend to be one. The entry keeps
    /// its slot, its arena bytes and its five RMW entities for the executor's
    /// lifetime: detaching is not releasing. Resolution 2 of issue 1496 —
    /// [`release_action_server_raw`](Self::release_action_server_raw), over the
    /// arena's free list — is what gives those back; this keeps them. What it
    /// does is cut the one edge that outlives the owner: the registered
    /// `context`, and the two callbacks that dereference it.
    ///
    /// After this call the entry answers a late `send_goal` with a REJECT and a
    /// late `cancel_goal` with an ACCEPT (`detached_goal_callback` /
    /// `detached_cancel_callback`), and the post-accept hook is cleared.
    /// Nothing reads `context` again, so the owner's storage may die.
    ///
    /// Returns `false` when `entry_index` holds no live entry or the entry is
    /// not an action server; the caller should treat that as "nothing to
    /// detach", which is the normal state for a server that was created and
    /// never registered.
    ///
    /// # Safety
    /// `entry_index` must be the index of an entry registered by
    /// [`register_action_server_raw_sized`](Executor::register_action_server_raw_sized)
    /// with **these same const parameters**. The callbacks and the context sit
    /// behind `ActionServerCore<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>`
    /// in the entry, so their offsets are a function of those four numbers and
    /// a mismatch writes into the core's buffers instead. The `EntryKind`
    /// check below catches a wrong KIND, never wrong sizes — the same contract
    /// [`action_client_core_mut`](Executor::action_client_core_mut) and
    /// [`service_client_entry_mut`](Executor::service_client_entry_mut) carry.
    pub(crate) unsafe fn detach_action_server_raw_sized<
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
        const MAX_GOALS: usize,
    >(
        &mut self,
        entry_index: usize,
    ) -> bool {
        let Some(meta) = self.entries.get(entry_index).and_then(|e| e.as_ref()) else {
            return false;
        };
        if !matches!(meta.kind, EntryKind::ActionServer) {
            return false;
        }
        let offset = meta.offset;
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let entry = &mut *(arena_ptr.add(offset)
                as *mut ActionServerRawArenaEntry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, MAX_GOALS>);
            entry.goal_callback = detached_goal_callback;
            entry.cancel_callback = detached_cancel_callback;
            entry.accepted_callback = None;
            entry.context = core::ptr::null_mut();
        }
        true
    }

    /// [`detach_action_server_raw_sized`](Executor::detach_action_server_raw_sized)
    /// for an entry registered through the default-sized
    /// [`register_action_server_raw`](Executor::register_action_server_raw).
    ///
    /// Takes the handle rather than a bare index so the caller cannot name a
    /// subscription slot by accident: an [`ActionServerRawHandle`] is only ever
    /// produced by the raw registration path.
    ///
    /// # Safety
    /// `handle` must have come from `register_action_server_raw` — the
    /// DEFAULT-sized entry point. A handle from
    /// `register_action_server_raw_sized::<…>` with other const parameters must
    /// be detached through the sized call with the same ones.
    pub(crate) unsafe fn detach_action_server_raw(
        &mut self,
        handle: &ActionServerRawHandle,
    ) -> bool {
        unsafe {
            self.detach_action_server_raw_sized::<
                { crate::config::DEFAULT_RX_BUF_SIZE },
                { crate::config::DEFAULT_RX_BUF_SIZE },
                { crate::config::DEFAULT_RX_BUF_SIZE },
                4,
            >(handle.entry_index)
        }
    }

    /// Re-point a default-sized raw action SERVER entry's callback `context`
    /// at `context` — issue 2015, the server half of
    /// [`retarget_action_client_raw`](Executor::retarget_action_client_raw).
    ///
    /// The C++ `rclcpp_action::Server<A>` registers its storage address as the
    /// entry's context. Moving the object (into an `rclcpp::Owned`, which is
    /// what `rclcpp_action::create_server` returns) relocated the storage and
    /// left the entry naming the moved-from bytes, so the first goal after the
    /// move was dispatched through dead memory and every later one rejected.
    ///
    /// # Safety
    /// As [`detach_action_server_raw`](Executor::detach_action_server_raw):
    /// `handle` must come from the DEFAULT-sized `register_action_server_raw`.
    /// `context` must be valid for as long as the entry may dispatch.
    pub(crate) unsafe fn retarget_action_server_raw(
        &mut self,
        handle: &ActionServerRawHandle,
        context: *mut core::ffi::c_void,
    ) -> bool {
        let Some(meta) = self
            .entries
            .get(handle.entry_index)
            .and_then(|e| e.as_ref())
        else {
            return false;
        };
        if !matches!(meta.kind, EntryKind::ActionServer) {
            return false;
        }
        let offset = meta.offset;
        unsafe {
            let entry = &mut *((self.arena.as_mut_ptr() as *mut u8).add(offset)
                as *mut ActionServerRawArenaEntry<
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    4,
                >);
            entry.context = context;
        }
        true
    }

    /// Detach a raw action CLIENT's arena entry from its owner's storage —
    /// issue 1496, the client half.
    ///
    /// Same shape as
    /// [`detach_action_server_raw`](Executor::detach_action_server_raw) and one
    /// step simpler: the client entry's three callbacks are already
    /// `Option`s that `action_client_raw_try_process` guards with
    /// `if let Some(cb)`, so clearing them is enough to make a late reply,
    /// feedback sample or result a no-op rather than a call through a dead
    /// `context`.
    ///
    /// # Safety
    /// `entry_index` must be the index of an entry registered by
    /// [`register_action_client_raw`](Executor::register_action_client_raw) —
    /// the DEFAULT-sized entry point, which is the only one the C and C++ sched tasks
    /// use and the same assumption
    /// [`action_client_core_mut`](Executor::action_client_core_mut) makes on
    /// every poll.
    pub(crate) unsafe fn detach_action_client_raw(&mut self, entry_index: usize) -> bool {
        let Some(meta) = self.entries.get(entry_index).and_then(|e| e.as_ref()) else {
            return false;
        };
        if !matches!(meta.kind, EntryKind::ActionClient) {
            return false;
        }
        let offset = meta.offset;
        let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let entry = &mut *(arena_ptr.add(offset)
                as *mut ActionClientRawArenaEntry<
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                >);
            entry.goal_response_callback = None;
            entry.feedback_callback = None;
            entry.result_callback = None;
            entry.context = core::ptr::null_mut();
        }
        true
    }

    /// RE-POINT a raw action client entry's callback `context` — issue 1496.
    ///
    /// The C++ client registers its own storage address as the entry's
    /// context; a move relocates that storage, so the entry must follow it or a
    /// moved-from temporary leaves it naming dead bytes. `false`, touching
    /// nothing, when `entry_index` is not a live action client.
    ///
    /// # Safety
    /// The entry must have been registered through the default-sized
    /// [`register_action_client_raw`](Executor::register_action_client_raw),
    /// and `context` must be valid for as long as the entry may dispatch.
    pub(crate) unsafe fn retarget_action_client_raw(
        &mut self,
        entry_index: usize,
        context: *mut core::ffi::c_void,
    ) -> bool {
        let Some(meta) = self.entries.get(entry_index).and_then(|e| e.as_ref()) else {
            return false;
        };
        if !matches!(meta.kind, EntryKind::ActionClient) {
            return false;
        }
        let offset = meta.offset;
        unsafe {
            let entry = &mut *((self.arena.as_mut_ptr() as *mut u8).add(offset)
                as *mut ActionClientRawArenaEntry<
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                    { crate::config::DEFAULT_RX_BUF_SIZE },
                >);
            entry.context = context;
        }
        true
    }

    /// RELEASE a raw action server — issue 1496's resolution 2.
    ///
    /// Where [`detach_action_server_raw_sized`](Self::detach_action_server_raw_sized)
    /// only cut the entry's edge to its owner, this ends the entry: it is
    /// dropped in place, so its three service servers and two publishers are
    /// destroyed and the action leaves the graph; its callback slot is freed
    /// (`NROS_EXECUTOR_MAX_CBS`), and its arena bytes go back to the
    /// executor's free list, where the next registration that fits reuses
    /// them. A program that creates and destroys action servers in a loop
    /// therefore runs forever instead of exhausting the slot table and then
    /// the arena.
    ///
    /// `false`, touching nothing, when `entry_index` is not a live action
    /// server.
    ///
    /// The const parameters are no longer load-bearing (issue 1631): the
    /// bytes released are the ones the registration RECORDED, so a mismatch
    /// cannot release the wrong length. They stay so existing callers compile.
    ///
    /// # Safety
    /// No [`ActionServerRawHandle`] naming the entry may be used afterwards —
    /// the slot is handed to the next registration.
    pub(crate) unsafe fn release_action_server_raw_sized<
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
        const MAX_GOALS: usize,
    >(
        &mut self,
        entry_index: usize,
    ) -> bool {
        unsafe { self.release_entry(entry_index, EntryKind::ActionServer) }
    }

    /// [`release_action_server_raw_sized`](Self::release_action_server_raw_sized)
    /// for an entry registered through the default-sized
    /// [`register_action_server_raw`](Executor::register_action_server_raw).
    ///
    /// # Safety
    /// As the sized form; `handle` must not be used afterwards.
    pub(crate) unsafe fn release_action_server_raw(
        &mut self,
        handle: &ActionServerRawHandle,
    ) -> bool {
        unsafe {
            self.release_action_server_raw_sized::<
                { crate::config::DEFAULT_RX_BUF_SIZE },
                { crate::config::DEFAULT_RX_BUF_SIZE },
                { crate::config::DEFAULT_RX_BUF_SIZE },
                4,
            >(handle.entry_index)
        }
    }

    /// RELEASE a raw action client registered through the default-sized
    /// [`register_action_client_raw`](Executor::register_action_client_raw) —
    /// issue 1496. Drops the entry (its three service clients and feedback
    /// subscription are destroyed), frees its callback slot and returns its
    /// arena bytes for reuse.
    ///
    /// # Safety
    /// As [`release_action_server_raw_sized`](Self::release_action_server_raw_sized),
    /// for the default-sized client entry.
    pub(crate) unsafe fn release_action_client_raw(&mut self, entry_index: usize) -> bool {
        unsafe {
            self.release_action_client_raw_sized::<
                { crate::config::DEFAULT_RX_BUF_SIZE },
                { crate::config::DEFAULT_RX_BUF_SIZE },
                { crate::config::DEFAULT_RX_BUF_SIZE },
            >(entry_index)
        }
    }

    /// The sized form of [`release_action_client_raw`](Self::release_action_client_raw).
    ///
    /// As for the server, the const parameters are no longer load-bearing
    /// (issue 1631): the released length is the recorded one.
    ///
    /// # Safety
    /// No copy of `entry_index` may be used afterwards.
    pub(crate) unsafe fn release_action_client_raw_sized<
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
    >(
        &mut self,
        entry_index: usize,
    ) -> bool {
        unsafe { self.release_entry(entry_index, EntryKind::ActionClient) }
    }
}

// ============================================================================
// Raw action server handle
// ============================================================================

/// Handle to a raw (untyped) action server registered in the executor's arena.
///
/// Returned by [`ExecutorFfi::register_action_server_raw()`](crate::executor::ffi::ExecutorFfi::register_action_server_raw). Provides methods
/// to interact with the server using raw CDR bytes.
#[repr(C)]
#[allow(clippy::type_complexity)]
pub struct ActionServerRawHandle {
    pub(crate) entry_index: usize,
    publish_feedback_fn:
        unsafe fn(*mut u8, &nros_core::GoalUuid, *const u8, usize) -> Result<(), NodeError>,
    complete_goal_fn: unsafe fn(
        *mut u8,
        &nros_core::GoalUuid,
        nros_core::GoalStatusCode,
        *const u8,
        usize,
    ) -> Result<(), NodeError>,
    set_goal_status_fn: unsafe fn(*mut u8, &nros_core::GoalUuid, nros_core::GoalStatusCode),
    active_goal_count_fn: unsafe fn(*const u8) -> usize,
    goal_exists_fn: unsafe fn(*const u8, &nros_core::GoalUuid) -> bool,
    expire_goals_fn: unsafe fn(*mut u8) -> usize,
    for_each_active_goal_fn: unsafe fn(*const u8, &mut dyn FnMut(&RawActiveGoal)),
}

impl Clone for ActionServerRawHandle {
    fn clone(&self) -> Self {
        *self
    }
}

impl Copy for ActionServerRawHandle {}

/// Sentinel value indicating an `ActionServerRawHandle` is not bound to an
/// arena entry yet. Used to replace `Option<...>` with a
/// `#[repr(C)]`-compatible inline field.
///
/// Function pointers are populated with `unreachable_*` stubs that panic
/// if anyone is reckless enough to dispatch through an unbound handle —
/// callers must check `entry_index == INVALID_ENTRY_INDEX` first.
pub const INVALID_ENTRY_INDEX: usize = usize::MAX;

impl ActionServerRawHandle {
    /// Construct a sentinel handle representing "not registered yet".
    ///
    /// All function pointers are unreachable stubs; only valid use is
    /// to populate `#[repr(C)]` storage that is later overwritten by a
    /// real handle (or queried via `is_invalid()` to skip operations).
    pub(crate) const fn invalid() -> Self {
        unsafe fn unreachable_publish_feedback(
            _: *mut u8,
            _: &nros_core::GoalUuid,
            _: *const u8,
            _: usize,
        ) -> Result<(), NodeError> {
            unreachable!("ActionServerRawHandle::publish_feedback called on invalid handle")
        }
        unsafe fn unreachable_complete_goal(
            _: *mut u8,
            _: &nros_core::GoalUuid,
            _: nros_core::GoalStatusCode,
            _: *const u8,
            _: usize,
        ) -> Result<(), NodeError> {
            unreachable!("ActionServerRawHandle::complete_goal called on invalid handle")
        }
        unsafe fn unreachable_set_goal_status(
            _: *mut u8,
            _: &nros_core::GoalUuid,
            _: nros_core::GoalStatusCode,
        ) {
            unreachable!("ActionServerRawHandle::set_goal_status called on invalid handle")
        }
        unsafe fn unreachable_active_goal_count(_: *const u8) -> usize {
            unreachable!("ActionServerRawHandle::active_goal_count called on invalid handle")
        }
        unsafe fn unreachable_goal_exists(_: *const u8, _: &nros_core::GoalUuid) -> bool {
            unreachable!("ActionServerRawHandle::goal_exists called on invalid handle")
        }
        unsafe fn unreachable_expire_goals(_: *mut u8) -> usize {
            unreachable!("ActionServerRawHandle::expire_goals called on invalid handle")
        }
        unsafe fn unreachable_for_each_active_goal(
            _: *const u8,
            _: &mut dyn FnMut(&RawActiveGoal),
        ) {
            unreachable!("ActionServerRawHandle::for_each_active_goal called on invalid handle")
        }
        Self {
            entry_index: INVALID_ENTRY_INDEX,
            publish_feedback_fn: unreachable_publish_feedback,
            complete_goal_fn: unreachable_complete_goal,
            set_goal_status_fn: unreachable_set_goal_status,
            active_goal_count_fn: unreachable_active_goal_count,
            goal_exists_fn: unreachable_goal_exists,
            expire_goals_fn: unreachable_expire_goals,
            for_each_active_goal_fn: unreachable_for_each_active_goal,
        }
    }

    /// `true` if this handle is the sentinel returned by `Self::invalid()`.
    pub(crate) const fn is_invalid(&self) -> bool {
        self.entry_index == INVALID_ENTRY_INDEX
    }
}

impl Default for ActionServerRawHandle {
    fn default() -> Self {
        Self::invalid()
    }
}

impl ActionServerRawHandle {
    /// Get the [`HandleId`] for this action server.
    pub(crate) fn handle_id(&self) -> HandleId {
        HandleId::for_owned_slot(self.entry_index)
    }

    /// Publish feedback with raw CDR bytes (untyped variant).
    ///
    /// Used by the C API when feedback is already serialised.
    pub(crate) fn publish_feedback_raw(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        feedback_data: &[u8],
    ) -> Result<(), NodeError> {
        let meta = executor.entries[self.entry_index]
            .as_ref()
            .ok_or(NodeError::BufferTooSmall)?;
        let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let data_ptr = arena_ptr.add(meta.offset);
            (self.publish_feedback_fn)(
                data_ptr,
                goal_id,
                feedback_data.as_ptr(),
                feedback_data.len(),
            )
        }
    }

    /// Complete a goal with raw CDR result bytes (untyped variant).
    ///
    /// Moves the goal from the active set to the completed-results slab.
    ///
    /// # Errors
    ///
    /// `NodeError::BufferTooSmall` when the handle slot has been removed from
    /// the executor, or when `result_data` exceeds the server's `RESULT_BUF`
    /// and so cannot be retained for a later `get_result` (issue 0796 — this
    /// used to return `()` and swallow both).
    pub(crate) fn complete_goal_raw(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        status: nros_core::GoalStatusCode,
        result_data: &[u8],
    ) -> Result<(), NodeError> {
        let meta = executor.entries[self.entry_index]
            .as_ref()
            .ok_or(NodeError::BufferTooSmall)?;
        let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
        unsafe {
            let data_ptr = arena_ptr.add(meta.offset);
            (self.complete_goal_fn)(
                data_ptr,
                goal_id,
                status,
                result_data.as_ptr(),
                result_data.len(),
            )
        }
    }

    /// Update a goal's status without completing it.
    ///
    /// Use this to transition a goal to `Executing` or `Canceling`
    /// while it is still active. To finish a goal, use [`complete_goal_raw`](Self::complete_goal_raw).
    pub(crate) fn set_goal_status(
        &self,
        executor: &mut Executor,
        goal_id: &nros_core::GoalUuid,
        status: nros_core::GoalStatusCode,
    ) {
        if let Some(meta) = executor.entries[self.entry_index].as_ref() {
            let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
            unsafe {
                let data_ptr = arena_ptr.add(meta.offset);
                (self.set_goal_status_fn)(data_ptr, goal_id, status);
            }
        }
    }

    /// Get the number of currently active goals.
    ///
    /// Returns 0 if the action server handle has been removed from the executor.
    pub(crate) fn active_goal_count(&self, executor: &Executor) -> usize {
        match executor.entries[self.entry_index].as_ref() {
            Some(meta) => {
                let arena_ptr = executor.arena.as_ptr() as *const u8;
                unsafe {
                    let data_ptr = arena_ptr.add(meta.offset);
                    (self.active_goal_count_fn)(data_ptr)
                }
            }
            None => 0,
        }
    }

    /// Is `goal_id` a goal this server still knows about? — phase-417 W4.b.
    ///
    /// The raw twin of [`ActionServerHandle::goal_exists`], and what the C
    /// surface's `rclc_action_server_goal_exists` and the C++
    /// `Server<A>::goal_exists` both resolve to. Active OR completed-with-a-
    /// retained-result; `false` once the slot is gone from the executor.
    pub(crate) fn goal_exists(&self, executor: &Executor, goal_id: &nros_core::GoalUuid) -> bool {
        match executor.entries[self.entry_index].as_ref() {
            Some(meta) => {
                let arena_ptr = executor.arena.as_ptr() as *const u8;
                unsafe {
                    let data_ptr = arena_ptr.add(meta.offset);
                    (self.goal_exists_fn)(data_ptr, goal_id)
                }
            }
            None => false,
        }
    }

    /// Eagerly reclaim delivered results — the raw twin of
    /// [`ActionServerHandle::expire_goals`], and what C's
    /// `rclc_action_expire_goals` resolves to. phase-417 W4.b.
    pub(crate) fn expire_goals(&self, executor: &mut Executor) -> usize {
        match executor.entries[self.entry_index].as_ref() {
            Some(meta) => {
                let arena_ptr = executor.arena.as_mut_ptr() as *mut u8;
                unsafe {
                    let data_ptr = arena_ptr.add(meta.offset);
                    (self.expire_goals_fn)(data_ptr)
                }
            }
            None => 0,
        }
    }

    /// Iterate over all currently active goals (raw/untyped variant).
    ///
    /// Calls `f` for each goal that has been accepted but not yet completed.
    pub(crate) fn for_each_active_goal(
        &self,
        executor: &Executor,
        mut f: impl FnMut(&RawActiveGoal),
    ) {
        if let Some(meta) = executor.entries[self.entry_index].as_ref() {
            let arena_ptr = executor.arena.as_ptr() as *const u8;
            unsafe {
                let data_ptr = arena_ptr.add(meta.offset);
                (self.for_each_active_goal_fn)(data_ptr, &mut f);
            }
        }
    }

    /// Look up the status of a single active goal by UUID.
    ///
    /// Returns `Some(status)` while the goal is still in the arena's
    /// `active_goals` vector. Returns `None` once the goal has been
    /// retired (completed + result delivered, or cancelled + acknowledged).
    ///
    /// This is the authoritative source of goal status — the C/C++ FFI
    /// layers call this from `rclc_action_get_goal_status` rather than
    /// reading a cached field on their own handle structs.
    pub(crate) fn goal_status(
        &self,
        executor: &Executor,
        goal_id: &nros_core::GoalUuid,
    ) -> Option<nros_core::GoalStatusCode> {
        let mut found = None;
        self.for_each_active_goal(executor, |g| {
            if g.goal_id.uuid == goal_id.uuid && found.is_none() {
                found = Some(g.status);
            }
        });
        found
    }
}

// ============================================================================
// Action client registration
// ============================================================================

/// Issue 2968 -- an action client's four endpoints, in the order they are
/// created (and dropped in reverse when a later one fails).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActionClientEndpoint {
    SendGoal,
    CancelGoal,
    GetResult,
    Feedback,
}

impl ActionClientEndpoint {
    pub(crate) const ALL: [Self; 4] = [
        Self::SendGoal,
        Self::CancelGoal,
        Self::GetResult,
        Self::Feedback,
    ];
}

/// Issue 2968 -- what an action's endpoints are named and placed from,
/// shared by the client's raw and typed registration and the raw server's
/// (#6561).
#[derive(Clone, Copy)]
pub(crate) struct ActionEndpointCtx<'a> {
    pub(crate) action_info: &'a ActionInfo<'a>,
    pub(crate) type_name: &'a str,
    pub(crate) hashes: ActionEndpointHashes<'a>,
    pub(crate) ns: &'a str,
    pub(crate) node_name: &'a str,
    pub(crate) domain_id: u32,
    pub(crate) session_idx: u8,
}

impl ActionEndpointCtx<'_> {
    fn topic_info<'b>(&'b self, key: &'b str, ty: &'b str, hash: &'b str) -> TopicInfo<'b> {
        let info = TopicInfo::new(key, ty, hash)
            .with_runtime_created(true)
            .with_namespace(self.ns)
            .with_domain(self.domain_id);
        if self.node_name.is_empty() {
            info
        } else {
            info.with_node_name(self.node_name)
        }
    }

    fn service_info<'b>(&'b self, key: &'b str, ty: &'b str, hash: &'b str) -> ServiceInfo<'b> {
        let info = ServiceInfo::new(key, ty, hash)
            .with_runtime_created(true)
            .with_namespace(self.ns)
            .with_domain(self.domain_id);
        if self.node_name.is_empty() {
            info
        } else {
            info.with_node_name(self.node_name)
        }
    }
}

/// issue 0870 — an endpoint's transport error is passed on, and logged with
/// the endpoint it came from: an action client declares four entities back to
/// back, so "one of them failed" is the least useful thing to say.
#[inline(never)]
fn action_client_endpoint_failed(what: &str, e: nros_rmw::TransportError) -> NodeError {
    nros_log::log_error!(
        nros_log::get_logger("nros_node"),
        "action client: {} failed: {:?}",
        what,
        e
    );
    NodeError::Transport(e)
}

// The core's state fields hold no resource, so a core whose endpoints are
// dropped one by one needs nothing else dropped (issue 2968's failure path).
const _: () = assert!(!core::mem::needs_drop::<super::action_core::ActionRequests>());

impl<'s> Executor<'s> {
    /// Issue 2968 -- the `ActionClientCore` at arena offset `core_offset`.
    ///
    /// # Safety
    ///
    /// `core_offset` must lie inside the arena, aligned for the core, as an
    /// offset from `init_action_client_core_in_place`'s caller contract is.
    unsafe fn action_client_core_ptr<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
    ) -> *mut ActionClientCore<G, R, F> {
        // SAFETY: the caller's contract keeps the offset inside the arena
        // slice, so `add` stays within one allocation.
        unsafe { (self.arena.as_mut_ptr() as *mut u8).add(core_offset) as *mut _ }
    }

    /// Issue 2968 -- build an action client's core in place at `core_offset`:
    /// its state, then each endpoint in creation order. When one fails, the
    /// endpoints already written are dropped in reverse order and its error
    /// returned; the caller then gives the entry's region back
    /// ([`Self::abandon_pending_entry`]). On `Ok` the core is fully
    /// initialised.
    ///
    /// # Safety
    ///
    /// `core_offset` must be the `core` field of an arena region this
    /// registration allocated for an entry holding an
    /// `ActionClientCore<G, R, F>`, not yet emplaced, so in bounds, aligned,
    /// and referred to by nothing else.
    pub(crate) unsafe fn init_action_client_core_in_place<
        const G: usize,
        const R: usize,
        const F: usize,
    >(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        // SAFETY: the caller's contract makes the pointer valid and aligned
        // for writes of the core.
        unsafe {
            ActionClientCore::<G, R, F>::init_state_in_place(
                self.action_client_core_ptr::<G, R, F>(core_offset),
            );
        }
        for (written, which) in ActionClientEndpoint::ALL.into_iter().enumerate() {
            if let Err(e) = self.put_action_client_endpoint::<G, R, F>(core_offset, which, ctx) {
                for done in ActionClientEndpoint::ALL[..written].iter().rev() {
                    // SAFETY: `done` precedes the failed endpoint, so its
                    // `put_action_client_endpoint` returned `Ok` and wrote the
                    // field; nothing has read, moved or dropped it since.
                    // Dropping it in place leaves the field uninitialised
                    // again, and the core is never dropped as a whole: its
                    // other fields need no drop (asserted above), and the
                    // caller gives the region back without reading it.
                    unsafe { self.drop_action_client_endpoint::<G, R, F>(core_offset, *done) };
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// Issue 2968 -- create one endpoint and write it into its field of the
    /// core at `core_offset`. Each endpoint has its own out-of-line writer, so
    /// its two names (256 B each) and its handle (648 B on the C backend) live
    /// in THAT frame, one endpoint at a time, instead of all four in the
    /// registration's. The pattern is the lifecycle servers' (`put_lc_srv`).
    /// One writer per endpoint, not one with a `match`: the arms of a single
    /// function do not share stack slots, so one writer measured 3,904 B,
    /// the four arms' locals side by side.
    ///
    /// On `Err` nothing was written. Callable only from
    /// [`Self::init_action_client_core_in_place`], whose contract covers
    /// `core_offset`.
    fn put_action_client_endpoint<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
        which: ActionClientEndpoint,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        match which {
            ActionClientEndpoint::SendGoal => self.put_ac_send_goal::<G, R, F>(core_offset, ctx),
            ActionClientEndpoint::CancelGoal => {
                self.put_ac_cancel_goal::<G, R, F>(core_offset, ctx)
            }
            ActionClientEndpoint::GetResult => self.put_ac_get_result::<G, R, F>(core_offset, ctx),
            ActionClientEndpoint::Feedback => self.put_ac_feedback::<G, R, F>(core_offset, ctx),
        }
    }

    #[inline(never)]
    fn put_ac_send_goal<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        // phase-338 W3 — per-channel types, matching the raw SERVER path, so an
        // `rcl_action` peer sees this client.
        let ty: heapless::String<256> =
            super::action_core::action_channel_type(ctx.type_name, "SendGoal");
        let key: heapless::String<256> = ctx.action_info.send_goal_key();
        let send_goal_info = ctx.service_info(&key, &ty, ctx.hashes.send_goal);
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_client(&send_goal_info, QoSProfile::services_default())
            .map_err(|e| action_client_endpoint_failed("send_goal client", e))?;
        // SAFETY: `init_action_client_core_in_place`'s contract makes the core
        // pointer valid and aligned; the field is uninitialised (written once,
        // here), so `write` drops nothing.
        unsafe {
            let core = self.action_client_core_ptr::<G, R, F>(core_offset);
            core::ptr::addr_of_mut!((*core).send_goal_client).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_ac_cancel_goal<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        let key: heapless::String<256> = ctx.action_info.cancel_goal_key();
        let cancel_goal_info = ctx.service_info(
            &key,
            "action_msgs::srv::dds_::CancelGoal_",
            ctx.hashes.cancel_goal,
        );
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_client(&cancel_goal_info, QoSProfile::services_default())
            .map_err(|e| action_client_endpoint_failed("cancel_goal client", e))?;
        // SAFETY: as in `put_ac_send_goal`.
        unsafe {
            let core = self.action_client_core_ptr::<G, R, F>(core_offset);
            core::ptr::addr_of_mut!((*core).cancel_goal_client).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_ac_get_result<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        let ty: heapless::String<256> =
            super::action_core::action_channel_type(ctx.type_name, "GetResult");
        let key: heapless::String<256> = ctx.action_info.get_result_key();
        let get_result_info = ctx.service_info(&key, &ty, ctx.hashes.get_result);
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_client(&get_result_info, QoSProfile::services_default())
            .map_err(|e| action_client_endpoint_failed("get_result client", e))?;
        // SAFETY: as in `put_ac_send_goal`.
        unsafe {
            let core = self.action_client_core_ptr::<G, R, F>(core_offset);
            core::ptr::addr_of_mut!((*core).get_result_client).write(h);
        }
        Ok(())
    }

    #[inline(never)]
    fn put_ac_feedback<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
        ctx: &ActionEndpointCtx<'_>,
    ) -> Result<(), NodeError> {
        let ty: heapless::String<256> =
            super::action_core::action_channel_type(ctx.type_name, "FeedbackMessage");
        let key: heapless::String<256> = ctx.action_info.feedback_key();
        let mut feedback_topic = TopicInfo::new(&key, &ty, ctx.hashes.feedback)
            .with_runtime_created(true)
            .with_namespace(ctx.ns)
            .with_domain(ctx.domain_id);
        if !ctx.node_name.is_empty() {
            feedback_topic = feedback_topic.with_node_name(ctx.node_name);
        }
        let h = self
            .session_at_mut(ctx.session_idx)
            .ok_or(NodeError::BackendMismatch)?
            .create_subscription(&feedback_topic, QoSProfile::BEST_EFFORT)
            .map_err(|e| action_client_endpoint_failed("feedback subscription", e))?;
        // SAFETY: as in `put_ac_send_goal`.
        unsafe {
            let core = self.action_client_core_ptr::<G, R, F>(core_offset);
            core::ptr::addr_of_mut!((*core).feedback_subscriber).write(h);
        }
        Ok(())
    }

    /// Issue 2968 -- drop one endpoint written by
    /// [`Self::put_action_client_endpoint`], in place.
    ///
    /// # Safety
    ///
    /// `which`'s field of the core at `core_offset` must be initialised and
    /// not yet dropped; it is uninitialised on return.
    unsafe fn drop_action_client_endpoint<const G: usize, const R: usize, const F: usize>(
        &mut self,
        core_offset: usize,
        which: ActionClientEndpoint,
    ) {
        use core::ptr::{addr_of_mut, drop_in_place};
        // SAFETY: the caller's contract -- the field is initialised and is
        // dropped exactly once, here.
        unsafe {
            let core = self.action_client_core_ptr::<G, R, F>(core_offset);
            match which {
                ActionClientEndpoint::SendGoal => {
                    drop_in_place(addr_of_mut!((*core).send_goal_client))
                }
                ActionClientEndpoint::CancelGoal => {
                    drop_in_place(addr_of_mut!((*core).cancel_goal_client))
                }
                ActionClientEndpoint::GetResult => {
                    drop_in_place(addr_of_mut!((*core).get_result_client))
                }
                ActionClientEndpoint::Feedback => {
                    drop_in_place(addr_of_mut!((*core).feedback_subscriber))
                }
            }
        }
    }
}

impl<'s> Executor<'s> {
    /// Register a raw action client with the executor.
    ///
    /// Creates service clients for send_goal, cancel_goal, get_result, and a
    /// feedback subscriber. The executor polls these during `spin_once` and
    /// invokes the provided callbacks when responses/feedback arrive.
    ///
    /// # Arguments
    /// * `action_name` — action name (e.g., "/fibonacci")
    /// * `type_name` — action type (e.g., "example_interfaces::action::dds_::Fibonacci_")
    /// * `type_hash` — type hash (e.g., "TypeHashNotSupported")
    /// * `goal_response_callback` — called when goal is accepted/rejected
    /// * `feedback_callback` — called when feedback is received
    /// * `result_callback` — called when result is received
    /// * `context` — opaque pointer passed to all callbacks
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_action_client_raw(
        &mut self,
        spec: RawActionClientSpec<'_>,
    ) -> Result<ActionClientRawHandle, NodeError> {
        self.register_action_client_raw_sized::<
            { crate::config::DEFAULT_RX_BUF_SIZE },
            { crate::config::DEFAULT_RX_BUF_SIZE },
            { crate::config::DEFAULT_RX_BUF_SIZE },
        >(spec)
    }

    /// Register a raw action client with explicit buffer sizes.
    ///
    /// `spec.node_id` selects the target: `None` registers on the
    /// executor's own node, `Some(id)` routes the client's 4 underlying
    /// handles through the named Node's session.
    #[doc(hidden)]
    pub fn register_action_client_raw_sized<
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
    >(
        &mut self,
        spec: RawActionClientSpec<'_>,
    ) -> Result<ActionClientRawHandle, NodeError> {
        let RawActionClientSpec {
            node_id,
            action_name,
            type_name,
            type_hash,
            hashes,
            goal_response_callback,
            feedback_callback,
            result_callback,
            cancel_response_callback,
            request_result_on_accept,
            context,
        } = spec;

        type Entry<const GB: usize, const RB: usize, const FB: usize> =
            ActionClientRawArenaEntry<GB, RB, FB>;

        let slot = self.next_entry_slot()?;

        let action_info = ActionInfo::new(action_name, type_name, type_hash);
        // Issue 0656 — capture the domain BEFORE the session borrow below, for
        // the same reason `node_name`/`ns` are cloned here: the `&mut session`
        // in the create scope would otherwise conflict with `&self`.
        let domain_id = self.domain_id;
        let (node_name, ns, session_idx) = self.entity_identity(node_id)?;

        // Issue 2968 -- the entry's region FIRST, then each endpoint created
        // and written into it in place, one per out-of-line call. Creating all
        // four here and handing them to the core by value kept four handles
        // (648 B each on the C backend) and seven 256 B names live in this
        // frame at once: 6,888 B, over the 4 KiB `max_frame` cap.
        let offset = self.arena_alloc::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>>()?;
        let ctx = ActionEndpointCtx {
            action_info: &action_info,
            type_name,
            hashes,
            ns: &ns,
            node_name: &node_name,
            domain_id,
            session_idx,
        };
        let core_offset =
            offset + core::mem::offset_of!(Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>, core);
        // SAFETY: `core_offset` is the `core` field of the entry region
        // `arena_alloc` just handed out for this type, so it is in bounds and
        // aligned for `ActionClientCore<..>`, and nothing else refers to the
        // region until `emplace_entry` below.
        if let Err(e) = unsafe {
            self.init_action_client_core_in_place::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>(
                core_offset,
                &ctx,
            )
        } {
            self.abandon_pending_entry();
            return Err(e);
        }

        // Issue 2360 — written in place: building the core (and its buffers)
        // as a value and moving it in kept them on this frame.
        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>;
            core::ptr::addr_of_mut!((*entry_ptr).goal_response_callback)
                .write(goal_response_callback);
            core::ptr::addr_of_mut!((*entry_ptr).feedback_callback).write(feedback_callback);
            core::ptr::addr_of_mut!((*entry_ptr).result_callback).write(result_callback);
            core::ptr::addr_of_mut!((*entry_ptr).cancel_response_callback)
                .write(cancel_response_callback);
            core::ptr::addr_of_mut!((*entry_ptr).request_result_on_accept)
                .write(request_result_on_accept);
            core::ptr::addr_of_mut!((*entry_ptr).context).write(context);
            // The entry's own fields, named with no `..`: a field added to it
            // fails here until it is written above.
            let Entry {
                core: _,
                goal_response_callback: _,
                feedback_callback: _,
                result_callback: _,
                cancel_response_callback: _,
                request_result_on_accept: _,
                context: _,
            } = &*entry_ptr;
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ActionClient,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            try_process: action_client_raw_try_process::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>,
            drop_fn: drop_entry::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(spec.action_name));
        // SAFETY: the core was built at `core_offset` above and is `slot`'s.
        unsafe {
            self.arm_entry_wake::<super::action_core::ActionClientCore<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
            >>(slot, core_offset, |c, w| c.register_waker(w));
        }
        self.apply_node_default_sched(slot, node_id, None);

        Ok(ActionClientRawHandle { entry_index: slot })
    }

    /// RFC-0041 / Phase 239.2 — register a **typed callback** action client.
    /// Goal-response / feedback / result are eager-drained at `spin_once` and
    /// dispatched as deserialized `A::Feedback` / `A::Result` to the typed
    /// closures. Returns the scheduling [`HandleId`] and a `*mut` to the arena
    /// entry's core (used to build the typed
    /// [`ActionClientCallback`](super::handles::ActionClientCallback)).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn register_action_client_callback<
        A,
        GRespF,
        FbF,
        ResF,
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
    >(
        &mut self,
        node_id: Option<super::node_record::NodeId>,
        action_name: &str,
        type_name: &str,
        type_hash: &str,
        feedback_depth: u16,
        on_goal_response: GRespF,
        on_feedback: FbF,
        on_result: ResF,
    ) -> Result<
        (
            HandleId,
            *mut ActionClientCore<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>,
        ),
        NodeError,
    >
    where
        A: nros_core::RosAction + 'static,
        GRespF: FnMut(&nros_core::GoalUuid, bool) + 'static,
        FbF: FnMut(&nros_core::GoalUuid, &A::Feedback) + 'static,
        ResF: FnMut(&nros_core::GoalUuid, nros_core::GoalStatusCode, &A::Result) + 'static,
    {
        type Entry<A, G, Fb, R, const GB: usize, const RB: usize, const FB: usize> =
            ActionClientCallbackEntry<A, G, Fb, R, GB, RB, FB>;

        let slot = self.next_entry_slot()?;
        let action_info = ActionInfo::new(action_name, type_name, type_hash);
        // Issue 1913 — each endpoint on its own type's hash.
        let hashes = ActionEndpointHashes::of::<A>();
        // Phase 244 E3 (RFC-0044) — register the `action_msgs` protocol types
        // (CancelGoal_{Request,Response}, GoalStatusArray) the client's cancel
        // service + status subscription serialize, before creating those
        // entities. Generated `impl RosAction` overrides this (default no-op);
        // replaces the example's hand-rolled `#[cfg(rmw-cyclonedds)]` block.
        A::register_protocol_types().map_err(|()| NodeError::ActionCreationFailed)?;
        // Issue 0656 — capture the domain BEFORE the session borrow below, for
        // the same reason `node_name`/`ns` are cloned here: the `&mut session`
        // in the create scope would otherwise conflict with `&self`.
        let domain_id = self.domain_id;
        let (node_name, ns, session_idx) = self.entity_identity(node_id)?;

        // Phase 239.5 — trailing-allocate the feedback QoS-depth buffer alongside
        // the entry (ring for depth > 1, triple for depth ≤ 1), then drain
        // `core.feedback_subscriber` into it in the dispatcher.
        let (_slot_count, trailing_bytes) =
            buffered_region_size(feedback_depth as u32, FEEDBACK_BUF);
        let (offset, trailing_offset) = self.arena_alloc_with_trailing::<Entry<
            A,
            GRespF,
            FbF,
            ResF,
            GOAL_BUF,
            RESULT_BUF,
            FEEDBACK_BUF,
        >>(trailing_bytes)?;
        // Issue 2968 -- the core is built in that region, an endpoint per
        // out-of-line call, as on the raw path above: building it as a value
        // here put four handles and its 3 KiB of buffers on this frame.
        let ctx = ActionEndpointCtx {
            action_info: &action_info,
            type_name,
            hashes,
            ns: &ns,
            node_name: &node_name,
            domain_id,
            session_idx,
        };
        let core_offset = offset
            + core::mem::offset_of!(
                Entry<A, GRespF, FbF, ResF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>,
                core
            );
        // SAFETY: `core_offset` is the `core` field of the entry region
        // `arena_alloc_with_trailing` just handed out for this type, so it is
        // in bounds and aligned for `ActionClientCore<..>`, and nothing else
        // refers to the region until `emplace_entry` below.
        if let Err(e) = unsafe {
            self.init_action_client_core_in_place::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>(
                core_offset,
                &ctx,
            )
        } {
            self.abandon_pending_entry();
            return Err(e);
        }
        let buf_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(trailing_offset) };
        let feedback_buffer = if feedback_depth <= 1 {
            BufferStrategy::Triple(unsafe { TripleBuffer::init(buf_ptr, FEEDBACK_BUF) })
        } else {
            BufferStrategy::Ring(unsafe {
                SpscRing::init(buf_ptr, FEEDBACK_BUF, feedback_depth as usize)
            })
        };
        let core_ptr = unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset)
                as *mut Entry<A, GRespF, FbF, ResF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>;
            // Issue 2968 -- `core` is already in place; the rest of the entry
            // is written field by field around it, never as a whole value.
            core::ptr::addr_of_mut!((*entry_ptr).feedback_buffer).write(feedback_buffer);
            core::ptr::addr_of_mut!((*entry_ptr).on_goal_response).write(on_goal_response);
            core::ptr::addr_of_mut!((*entry_ptr).on_feedback).write(on_feedback);
            core::ptr::addr_of_mut!((*entry_ptr).on_result).write(on_result);
            core::ptr::addr_of_mut!((*entry_ptr)._phantom).write(core::marker::PhantomData);
            // The entry's own fields, named with no `..`: a field added to it
            // fails here until it is written above.
            let ActionClientCallbackEntry {
                core: _,
                feedback_buffer: _,
                on_goal_response: _,
                on_feedback: _,
                on_result: _,
                _phantom: _,
            } = &*entry_ptr;
            // Phase-573 W2b — a raw place, not `&mut .. as *mut`: a pointer
            // made from a temporary reference is a child of it, and the
            // dispatcher's own write to the entry disables it, so the next
            // send through the handle would be UB.
            core::ptr::addr_of_mut!((*entry_ptr).core)
        };

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ActionClient,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            try_process: action_client_callback_try_process::<
                A,
                GRespF,
                FbF,
                ResF,
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
            >,
            drop_fn: drop_entry::<Entry<A, GRespF, FbF, ResF, GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Text(action_name));
        // SAFETY: the core was built at `core_offset` above and is `slot`'s.
        unsafe {
            self.arm_entry_wake::<super::action_core::ActionClientCore<
                GOAL_BUF,
                RESULT_BUF,
                FEEDBACK_BUF,
            >>(slot, core_offset, |c, w| c.register_waker(w));
        }
        self.apply_node_default_sched(slot, node_id, None);
        Ok((self.handle_for(slot), core_ptr))
    }
}

impl<'s> Executor<'s> {
    /// Register an existing `ActionClientCore` with the executor for async polling.
    ///
    /// Unlike `register_action_client_raw` (which creates new transport handles),
    /// this takes ownership of an existing core. Use this when the core was
    /// already created by the C/C++ action client init.
    #[doc(hidden)]
    pub(crate) fn register_action_client_core<
        const GOAL_BUF: usize,
        const RESULT_BUF: usize,
        const FEEDBACK_BUF: usize,
    >(
        &mut self,
        core: ActionClientCore<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>,
        goal_response_callback: Option<RawGoalResponseCallback>,
        feedback_callback: Option<RawFeedbackCallback>,
        result_callback: Option<RawResultCallback>,
        cancel_response_callback: Option<RawCancelResponseCallback>,
        context: *mut core::ffi::c_void,
    ) -> Result<ActionClientRawHandle, NodeError> {
        type Entry<const GB: usize, const RB: usize, const FB: usize> =
            ActionClientRawArenaEntry<GB, RB, FB>;

        let slot = self.next_entry_slot()?;
        let offset = self.arena_alloc::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>>()?;

        unsafe {
            let arena_ptr = self.arena.as_mut_ptr() as *mut u8;
            let entry_ptr = arena_ptr.add(offset) as *mut Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>;
            core::ptr::write(
                entry_ptr,
                Entry {
                    core,
                    goal_response_callback,
                    feedback_callback,
                    result_callback,
                    cancel_response_callback,
                    // A C/C++ init's core: its caller asks for the result.
                    request_result_on_accept: false,
                    context,
                },
            );
        }

        let meta = CallbackMeta {
            offset,
            kind: EntryKind::ActionClient,
            arena_len: super::arena::ArenaLen::UNRECORDED,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::Always,
            try_process: action_client_raw_try_process::<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>,
            drop_fn: drop_entry::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>>,
        };
        self.emplace_entry(slot, meta, TraceName::Slot("action_client", slot));
        // SAFETY: the entry was written at `offset` above and is `slot`'s.
        unsafe {
            self.arm_entry_wake::<Entry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF>>(
                slot,
                offset,
                |e, w| e.core.register_waker(w),
            );
        }

        Ok(ActionClientRawHandle { entry_index: slot })
    }
}

/// Handle returned by [`ExecutorFfi::register_action_client_raw()`](crate::executor::ffi::ExecutorFfi::register_action_client_raw).
///
/// Provides methods to send goals, request results, and cancel goals
/// via the executor's non-blocking path.
pub struct ActionClientRawHandle {
    entry_index: usize,
}

impl ActionClientRawHandle {
    /// Get the entry index for this action client.
    pub(crate) fn entry_index(&self) -> usize {
        self.entry_index
    }
}

// ============================================================================
// phase-417 W4.b — the three terminal verbs
// ============================================================================

// Gated exactly like `executor::tests`: MockSession is the `ConcreteSession`
// only when no real backend is linked, and `from_session` needs `alloc`.
#[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
mod terminal_verb_tests {
    use super::*;
    use core::sync::atomic::{AtomicI8, Ordering};
    use nros_core::{CdrReader, CdrWriter, DeserError, Deserialize, SerError, Serialize};
    use nros_rmw::TransportError;

    use crate::mock::MockSession;

    /// The status the last `complete_goal_fn` call was handed. `-1` is "no
    /// call yet", which is what makes "the verb never reached `complete_goal`"
    /// distinguishable from "it reached it with the wrong status".
    static LAST_STATUS: AtomicI8 = AtomicI8::new(-1);

    #[derive(Default)]
    struct Unit;

    impl Serialize for Unit {
        fn serialize(&self, _w: &mut CdrWriter) -> Result<(), SerError> {
            Ok(())
        }
    }
    impl Deserialize for Unit {
        fn deserialize(_r: &mut CdrReader) -> Result<Self, DeserError> {
            Ok(Self)
        }
    }
    impl nros_core::RosMessage for Unit {
        const TYPE_NAME: &'static str = "test/action/Verbs_Unit";
        const TYPE_HASH: &'static str = "test_hash";
    }

    struct VerbAction;

    impl RosAction for VerbAction {
        type Goal = Unit;
        type Result = Unit;
        type Feedback = Unit;
        type SendGoalRequest = Unit;
        type SendGoalResponse = Unit;
        type GetResultRequest = Unit;
        type GetResultResponse = Unit;
        type FeedbackMessage = Unit;
        const ACTION_NAME: &'static str = "test/action/dds_/Verbs_";
        const ACTION_HASH: &'static str = "test_hash";
    }

    unsafe fn record_status(
        _data: *mut u8,
        _goal_id: &nros_core::GoalUuid,
        status: nros_core::GoalStatusCode,
        _result: Unit,
    ) -> Result<(), NodeError> {
        LAST_STATUS.store(status as i8, Ordering::SeqCst);
        Ok(())
    }

    unsafe fn unused_feedback(
        _data: *mut u8,
        _goal_id: &nros_core::GoalUuid,
        _fb: &Unit,
    ) -> Result<(), NodeError> {
        unreachable!("the terminal-verb test never publishes feedback")
    }

    unsafe fn unused_set_status(
        _data: *mut u8,
        _goal_id: &nros_core::GoalUuid,
        _status: nros_core::GoalStatusCode,
    ) {
        unreachable!("the terminal-verb test never sets a non-terminal status")
    }

    unsafe fn unused_count(_data: *const u8) -> usize {
        unreachable!("the terminal-verb test never counts active goals")
    }

    unsafe fn unused_for_each(_data: *const u8, _f: &mut dyn FnMut(&ActiveGoal<VerbAction>)) {
        unreachable!("the terminal-verb test never iterates active goals")
    }

    unsafe fn unused_goal_exists(_data: *const u8, _goal_id: &nros_core::GoalUuid) -> bool {
        unreachable!("the terminal-verb test never asks whether a goal exists")
    }

    unsafe fn unused_expire_goals(_data: *mut u8) -> usize {
        unreachable!("the terminal-verb test never expires goals")
    }

    unsafe fn never_processes(
        _data: *mut u8,
        _delta_us: u64,
        _slot: u8,
    ) -> Result<bool, TransportError> {
        Ok(false)
    }

    unsafe fn drops_nothing(_data: *mut u8) {}

    fn handle() -> ActionServerHandle<VerbAction> {
        ActionServerHandle {
            entry_index: 0,
            publish_feedback_fn: unused_feedback,
            complete_goal_fn: record_status,
            set_goal_status_fn: unused_set_status,
            active_goal_count_fn: unused_count,
            goal_exists_fn: unused_goal_exists,
            expire_goals_fn: unused_expire_goals,
            for_each_active_goal_fn: unused_for_each,
            _phantom: PhantomData,
        }
    }

    fn meta() -> CallbackMeta {
        CallbackMeta {
            offset: 0,
            kind: EntryKind::ActionServer,
            arena_len: crate::executor::arena::ArenaLen::UNRECORDED,
            try_process: never_processes,
            has_data: always_ready,
            pre_sample: no_pre_sample,
            invocation: InvocationMode::OnNewData,
            drop_fn: drops_nothing,
        }
    }

    /// Each verb must reach `complete_goal` with the SPEC state it is named
    /// for, and `cancel` must forward to `canceled` rather than be a second
    /// code path (RFC-0019: the wrapper spelling may double, the behaviour may
    /// not).
    ///
    /// The observation point is the handle's own `complete_goal_fn`, so a verb
    /// that quietly did nothing fails on `-1` and a verb wired to the wrong
    /// status fails on the discriminant — the two ways a forwarder goes wrong.
    #[test]
    fn terminal_verbs_carry_their_spec_state_and_cancel_forwards_to_canceled() {
        let mut executor = Executor::from_session(MockSession::new());
        executor.entries[0] = Some(meta());

        let h = handle();
        let goal = nros_core::GoalUuid::zero();

        LAST_STATUS.store(-1, Ordering::SeqCst);
        h.succeed(&mut executor, &goal, Unit).unwrap();
        assert_eq!(
            LAST_STATUS.load(Ordering::SeqCst),
            nros_core::GoalStatusCode::Succeeded as i8,
            "succeed() must terminate the goal as SUCCEEDED"
        );

        LAST_STATUS.store(-1, Ordering::SeqCst);
        h.abort(&mut executor, &goal, Unit).unwrap();
        assert_eq!(
            LAST_STATUS.load(Ordering::SeqCst),
            nros_core::GoalStatusCode::Aborted as i8,
            "abort() must terminate the goal as ABORTED"
        );

        // The renamed verb. `canceled` is the spelling C
        // (`rclc_action_canceled`), C++ (`ActionServer<A>::canceled`) and
        // rclcpp_action (`ServerGoalHandle::canceled`) all use.
        LAST_STATUS.store(-1, Ordering::SeqCst);
        h.canceled(&mut executor, &goal, Unit).unwrap();
        assert_eq!(
            LAST_STATUS.load(Ordering::SeqCst),
            nros_core::GoalStatusCode::Canceled as i8,
            "canceled() must terminate the goal as CANCELED"
        );

        // The entry was hand-built, not registered; hand it back before Drop
        // walks the arena.
        executor.entries[0] = None;
    }
}
