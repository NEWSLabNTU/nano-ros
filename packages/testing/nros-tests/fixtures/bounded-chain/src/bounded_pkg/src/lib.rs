//! The node of the bounded-chain acceptance image (RFC-0154 D1).
//!
//! A 50 Hz timer `on_tick` publishes a counter on `/bounded/tick`. The
//! subscription `tick_in` reads it back and only caches the latest value
//! (`sampled: true` in the contract), and a 20 Hz timer `on_sample`
//! publishes that value on `/bounded/out`. One node, so the image has one
//! level and no less urgent level's pass tail blocks the chain.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};
use std_msgs::msg::Int32;

pub struct Bounded;

impl Component for Bounded {
    const NAME: &'static str = "bounded";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(2, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("bounded"))?;
        let tick = node.create_publisher_for_topic::<Int32>("/bounded/tick")?;
        let out = node.create_publisher_for_topic::<Int32>("/bounded/out")?;
        let _s = node.create_subscription_for_callback_name::<Int32>("tick_in", "/bounded/tick")?;
        let _t = node.create_timer_for_callback_name("on_tick", TimerDuration::from_millis(20))?;
        let _u = node.create_timer_for_callback_name("on_sample", TimerDuration::from_millis(50))?;
        node.callback_for_name("on_tick").publishes_entity(&tick)?;
        node.callback_for_name("on_sample").publishes_entity(&out)?;
        Ok(())
    }
}

/// The counter `on_tick` publishes, and the latest value `tick_in` heard.
#[derive(Default)]
pub struct State {
    count: i32,
    latest: Option<i32>,
}

impl ExecutableNode for Bounded {
    type State = State;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        State::default()
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_tick" => {
                state.count = state.count.wrapping_add(1);
                let m = Int32 { data: state.count };
                if let Err(e) = ctx.publish_to_topic::<Int32, 8>("/bounded/tick", &m) {
                    log::error!("bounded: publish to /bounded/tick FAILED: {e:?}");
                }
            }
            "tick_in" => {
                if let Ok(m) = ctx.message::<Int32>() {
                    state.latest = Some(m.data);
                }
            }
            "on_sample" => {
                let Some(data) = state.latest else {
                    return;
                };
                if let Err(e) = ctx.publish_to_topic::<Int32, 8>("/bounded/out", &Int32 { data }) {
                    log::error!("bounded: publish to /bounded/out FAILED: {e:?}");
                }
            }
            _ => {}
        }
    }
}

nros::node!(Bounded);
