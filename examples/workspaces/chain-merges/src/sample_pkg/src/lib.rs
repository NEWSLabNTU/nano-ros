//! A 20 Hz timer that samples a 50 Hz and a 5 Hz input (RFC-0154 D9, M1 and M2).
//!
//! `/sample/fast` and `/sample/slow` are `sampled: true` inputs: each callback
//! only caches the latest stamp, and the timer reads both and publishes the
//! older one on `/sample/fused`, the data age of the merged sample. The faster
//! input is undersampled and the slower one read several times over.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};
use std_msgs::msg::Int32;

pub struct Sample;

impl Component for Sample {
    const NAME: &'static str = "sample";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("sample"))?;
        node.callback_group("merges")?;
        let fused = node.create_publisher_for_topic::<Int32>("/sample/fused")?;
        let _f = node.create_subscription_for_callback_name::<Int32>("on_fast", "/sample/fast")?;
        let _s = node.create_subscription_for_callback_name::<Int32>("on_slow", "/sample/slow")?;
        let _t = node.create_timer_for_callback_name("on_tick", TimerDuration::from_millis(50))?;
        node.callback_for_name("on_tick").publishes_entity(&fused)?;
        Ok(())
    }
}

/// The latest stamp of each sampled input.
#[derive(Default)]
pub struct Latest {
    fast: Option<i32>,
    slow: Option<i32>,
}

impl ExecutableNode for Sample {
    type State = Latest;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        Latest::default()
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_fast" => {
                if let Ok(m) = ctx.message::<Int32>() {
                    state.fast = Some(m.data);
                }
            }
            "on_slow" => {
                if let Ok(m) = ctx.message::<Int32>() {
                    state.slow = Some(m.data);
                }
            }
            "on_tick" => {
                // Nothing to merge until both inputs have been heard once.
                let (Some(fast), Some(slow)) = (state.fast, state.slow) else {
                    return;
                };
                let age = if fast.wrapping_sub(slow) < 0 {
                    fast
                } else {
                    slow
                };
                match ctx.publish_to_topic::<Int32, 8>("/sample/fused", &Int32 { data: age }) {
                    Ok(()) => {}
                    Err(e) => log::error!("sample: publish to /sample/fused FAILED: {e:?}"),
                }
            }
            _ => {}
        }
    }
}

nros::node!(Sample);
