//! GitHub #6840 — a `test_msgs/action/NestedMessage` server on `/nested`.
//!
//! Accepts every goal and completes it SUCCEEDED with [`known_result`], a
//! result whose members are DISTINCT non-zero values. A stock ROS 2 client
//! (`ros2 action send_goal`) decodes the reply with its own typesupport, so a
//! reply laid out as status + pad + a standalone result instead of ROS's ONE
//! CDR stream `{int8 status; Result result}` shows up there as wrong numbers in
//! the 8-byte members (`float64_value`, `int64_value`, `uint64_value`) under
//! XCDR1. `tests/ros2_action_layout_e2e.rs` asserts on those values; keep the
//! two in step (and the rclpy server there, which returns the same ones).

#![no_std]

use nros::{
    Callback, CallbackCtx, CancelResponse, Component, DeclarativeNode, ExecutableNode,
    GoalResponse, GoalStatusCode, NodeContext, NodeOptions, NodeResult, TickCtx,
};
use test_msgs::action::{NestedMessage, NestedMessageResult};

/// The action name the test drives.
const ACTION: &str = "/nested";

/// The result every goal completes with. Every member is set, and no two
/// numeric members share a value, so a member read from the wrong offset
/// cannot happen to read the right number.
pub fn known_result() -> NestedMessageResult {
    let mut r = NestedMessageResult::default();
    r.nested_field_no_pkg.duration_value.sec = 3;
    r.nested_field_no_pkg.duration_value.nanosec = 4;
    r.nested_field_no_pkg.time_value.sec = 5;
    r.nested_field_no_pkg.time_value.nanosec = 6;
    let b = &mut r.nested_field;
    b.bool_value = true;
    b.byte_value = 11;
    b.char_value = 65;
    b.float32_value = 2.5;
    b.float64_value = 1.5;
    b.int8_value = -3;
    b.uint8_value = 200;
    b.int16_value = -300;
    b.uint16_value = 400;
    b.int32_value = -50_000;
    b.uint32_value = 60_000;
    b.int64_value = -42;
    b.uint64_value = 7;
    r.nested_different_pkg.sec = 17;
    r.nested_different_pkg.nanosec = 18;
    r
}

pub struct NestedServer;

impl Component for NestedServer {
    const NAME: &'static str = "nested_action_server";

    // (publishers, service servers, service clients, action clients, action
    // servers) — issue 0857.
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 1);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("nested_action_server"))?;
        let _action = node.create_action_server_for_name_with_callbacks::<NestedMessage>(
            ACTION,
            "on_goal",
            "on_cancel",
            "on_accepted",
        )?;
        log::info!("Waiting for action goals");
        Ok(())
    }
}

impl ExecutableNode for NestedServer {
    type State = ();

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_goal" => {
                let _ = ctx.set_goal_response(GoalResponse::AcceptAndExecute);
            }
            "on_cancel" => {
                let _ = ctx.set_cancel_response(CancelResponse::Accept);
            }
            _ => {}
        }
    }

    fn tick(_state: &mut Self::State, ctx: &mut TickCtx<'_>) {
        // Collect first: `complete_goal_for_name` borrows `ctx` mutably.
        let mut goals: nros::heapless::Vec<nros::GoalUuid, 4> = nros::heapless::Vec::new();
        ctx.for_each_active_goal_for_name(ACTION, &mut |goal_id, _status: GoalStatusCode| {
            let _ = goals.push(*goal_id);
        });
        for goal_id in goals {
            // 256 B holds the whole one-stream response: header, status and a
            // result of ~80 bytes.
            match ctx.complete_goal_for_name::<NestedMessageResult, 256>(
                ACTION,
                &goal_id,
                GoalStatusCode::Succeeded,
                &known_result(),
            ) {
                Ok(()) => log::info!("Goal succeeded"),
                Err(_) => log::error!("complete_goal_for_name failed"),
            }
        }
    }
}

nros::node!(NestedServer);
