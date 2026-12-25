//! One node on the local-only backend (GitHub #7695): it publishes a counter
//! on `/count` and hears it back on its own subscription, and it serves
//! `/add_two_ints` to `local_rmw_caller` in the same image. Every endpoint is
//! in this image, so the backend delivers inside it with no network.
//!
//! Prints `I heard: [N]` per sample.

#![no_std]

use example_interfaces::srv::{AddTwoInts, AddTwoIntsRequest, AddTwoIntsResponse};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};
use std_msgs::msg::Int32;

pub struct LocalLoopback;

impl Component for LocalLoopback {
    const NAME: &'static str = "loopback";

    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 1, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("loopback"))?;
        let pub_count = node.create_publisher_for_topic::<Int32>("/count")?;
        let _sub = node.create_subscription_for_callback_name::<Int32>("on_count", "/count")?;
        let _srv = node.create_service_server_for_name_with_callback::<AddTwoInts>(
            "/add_two_ints",
            "handle_add",
        )?;
        let _timer =
            node.create_timer_for_callback_name("on_tick", TimerDuration::from_millis(100))?;
        node.callback_for_name("on_tick")
            .publishes_entity(&pub_count)?;
        Ok(())
    }
}

impl ExecutableNode for LocalLoopback {
    type State = i32;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_tick" => {
                *state = state.wrapping_add(1);
                let _ = ctx.publish_to_topic::<Int32, 16>("/count", &Int32 { data: *state });
            }
            "on_count" => {
                if let Ok(msg) = ctx.message::<Int32>() {
                    log::info!("I heard: [{}]", msg.data);
                }
            }
            "handle_add" => {
                if let Ok(req) = ctx.message::<AddTwoIntsRequest>() {
                    let reply = AddTwoIntsResponse { sum: req.a + req.b };
                    let _ = ctx.reply::<AddTwoIntsResponse, 64>(&reply);
                }
            }
            _ => {}
        }
    }
}

nros::node!(LocalLoopback);
