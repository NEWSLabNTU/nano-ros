//! Two 10 Hz sources on one clock: `/pair/a` and `/pair/b` (RFC-0154 D9).
//!
//! The same-rate pair the two fusion nodes match. Both timers run at the same
//! period T = 100 ms with no stated jitter, released on the image's 1 ms tick,
//! so M4's bound on the match window is T/2 + 2 ticks = 52 ms: `pair` matches
//! at the bound, `pair_tight` below it. Each sample
//! carries its publication stamp in milliseconds.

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

pub struct PairSource;

impl Component for PairSource {
    const NAME: &'static str = "pair_source";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(2, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("pair_source"))?;
        node.callback_group("merges")?;
        // The boot line the e2e test waits for before it counts samples.
        log::info!("chain-merges: pair_source registered");
        let a = node.create_publisher_for_topic::<Int32>("/pair/a")?;
        let b = node.create_publisher_for_topic::<Int32>("/pair/b")?;
        let _ta = node.create_timer_for_callback_name("on_a", TimerDuration::from_millis(100))?;
        let _tb = node.create_timer_for_callback_name("on_b", TimerDuration::from_millis(100))?;
        node.callback_for_name("on_a").publishes_entity(&a)?;
        node.callback_for_name("on_b").publishes_entity(&b)?;
        Ok(())
    }
}

impl ExecutableNode for PairSource {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_a" => {
                match ctx.publish_to_topic::<Int32, 8>("/pair/a", &Int32 { data: stamp_ms() }) {
                    Ok(()) => {}
                    Err(e) => log::error!("pair_source: publish to /pair/a FAILED: {e:?}"),
                }
            }
            "on_b" => {
                match ctx.publish_to_topic::<Int32, 8>("/pair/b", &Int32 { data: stamp_ms() }) {
                    Ok(()) => {}
                    Err(e) => log::error!("pair_source: publish to /pair/b FAILED: {e:?}"),
                }
            }
            _ => {}
        }
    }
}

nros::node!(PairSource);
