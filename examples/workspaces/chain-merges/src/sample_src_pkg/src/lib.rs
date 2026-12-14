//! A 50 Hz and a 5 Hz source: `/sample/fast` and `/sample/slow` (RFC-0154 D9).
//!
//! The multi-rate inputs `sample` reads at 20 Hz, one faster than the reader
//! and one slower (rules M1 and M2). Each sample carries its publication stamp
//! in milliseconds.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};
use std_msgs::msg::Int32;

/// The stamp every sample carries: the publisher's clock in milliseconds,
/// truncated to `i32`. One clock serves the whole image, which is what lets a
/// fusion node compare two stamps (RFC-0154 M4: "one clock").
fn stamp_ms() -> i32 {
    (nros::time::now_us() / 1000) as i32
}

pub struct SampleSource;

impl Component for SampleSource {
    const NAME: &'static str = "sample_source";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(2, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("sample_source"))?;
        node.callback_group("merges")?;
        let fast = node.create_publisher_for_topic::<Int32>("/sample/fast")?;
        let slow = node.create_publisher_for_topic::<Int32>("/sample/slow")?;
        let _tf = node.create_timer_for_callback_name("on_fast", TimerDuration::from_millis(20))?;
        let _ts =
            node.create_timer_for_callback_name("on_slow", TimerDuration::from_millis(200))?;
        node.callback_for_name("on_fast").publishes_entity(&fast)?;
        node.callback_for_name("on_slow").publishes_entity(&slow)?;
        Ok(())
    }
}

impl ExecutableNode for SampleSource {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_fast" => {
                match ctx.publish_to_topic::<Int32, 8>("/sample/fast", &Int32 { data: stamp_ms() })
                {
                    Ok(()) => {}
                    Err(e) => log::error!("sample_source: publish to /sample/fast FAILED: {e:?}"),
                }
            }
            "on_slow" => {
                match ctx.publish_to_topic::<Int32, 8>("/sample/slow", &Int32 { data: stamp_ms() })
                {
                    Ok(()) => {}
                    Err(e) => log::error!("sample_source: publish to /sample/slow FAILED: {e:?}"),
                }
            }
            _ => {}
        }
    }
}

nros::node!(SampleSource);
