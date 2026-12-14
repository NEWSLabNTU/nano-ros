//! An external event source, with and without a stated rate floor (RFC-0154 D9).
//!
//! Nothing in the image publishes `/event/in` or `/event/in_unbounded`; both
//! come from outside. The contract states `/event/in`'s rate (`min_rate` and
//! `max_rate`), so its chain gets a bound, and states no floor for
//! `/event/in_unbounded`, so the analysis names the missing `min_rate` instead.
//! Each callback forwards the sample unchanged.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::Int32;

pub struct Event;

impl Component for Event {
    const NAME: &'static str = "event";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(2, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("event"))?;
        node.callback_group("merges")?;
        let out = node.create_publisher_for_topic::<Int32>("/event/out")?;
        let out_u = node.create_publisher_for_topic::<Int32>("/event/out_unbounded")?;
        let _i = node.create_subscription_for_callback_name::<Int32>("on_event", "/event/in")?;
        let _u = node.create_subscription_for_callback_name::<Int32>(
            "on_event_unbounded",
            "/event/in_unbounded",
        )?;
        node.callback_for_name("on_event").publishes_entity(&out)?;
        node.callback_for_name("on_event_unbounded")
            .publishes_entity(&out_u)?;
        Ok(())
    }
}

impl ExecutableNode for Event {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let Ok(msg) = ctx.message::<Int32>() else {
            return;
        };
        let data = msg.data;
        match callback.as_str() {
            "on_event" => {
                match ctx.publish_to_topic::<Int32, 8>("/event/out", &Int32 { data: data }) {
                    Ok(()) => {}
                    Err(e) => log::error!("event: publish to /event/out FAILED: {e:?}"),
                }
            }
            "on_event_unbounded" => {
                match ctx
                    .publish_to_topic::<Int32, 8>("/event/out_unbounded", &Int32 { data: data })
                {
                    Ok(()) => {}
                    Err(e) => log::error!("event: publish to /event/out_unbounded FAILED: {e:?}"),
                }
            }
            _ => {}
        }
    }
}

nros::node!(Event);
