//! Talker Node pkg for the trace-capture acceptance: one 1 s timer whose
//! callback publishes `std_msgs/String` on `/chatter`, emits application
//! trace marker [`EGRESS_MARKER`] right after the publish (the actuator
//! command's egress, in an island's terms), then logs the `Publishing:` line.
//!
//! A capture of this image therefore holds, per tick: callback start, the
//! marker, callback end. The marker sits between the publish and the log, so
//! a decoded span shows how much of a callback's time is the publish and how
//! much is the log line.

// GitHub #7073.

#![no_std]

use core::fmt::Write as _;
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};
use std_msgs::msg::String as StringMsg;

/// The application marker the callback emits after each publish.
pub const EGRESS_MARKER: u32 = 3;

pub struct Talker;

impl Component for Talker {
    const NAME: &'static str = "talker";

    // issue 0857 — exact bounds: one publisher.
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("talker"))?;
        let pub_chatter = node.create_publisher_for_topic::<StringMsg>("/chatter")?;
        let _timer =
            node.create_timer_for_callback_name("on_tick", TimerDuration::from_millis(1000))?;
        node.callback_for_name("on_tick")
            .publishes_entity(&pub_chatter)?;
        Ok(())
    }
}

impl ExecutableNode for Talker {
    type State = u32;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() == "on_tick" {
            *state = state.wrapping_add(1);
            let mut msg = StringMsg::default();
            let _ = write!(msg.data, "Hello World: {}", *state);
            let _ = ctx.publish_to_topic::<StringMsg, 64>("/chatter", &msg);
            // The tick number rides on the marker, so a decoder can tie it to
            // the console's `Publishing:` line.
            let _ = nros::trace_marker::emit_app_marker(EGRESS_MARKER, *state);
            log::info!("Publishing: '{}'", msg.data);
        }
    }
}

nros::node!(Talker);
