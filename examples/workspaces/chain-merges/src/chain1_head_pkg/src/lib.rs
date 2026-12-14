//! The head of chain1, one of two unrelated chains on one core (RFC-0154 D9, D6).
//!
//! A 20 Hz timer publishes its stamp, in milliseconds, on `/chain1/mid`.
//! Each chain's two nodes run under callback group `chain1`, which the bringup
//! binds to task `chain1`: `merges_bringup` puts both chains' tasks on one
//! core with no reservation, `reserved_bringup` gives each a budget per period.
//! A node holds one group, because a node is registered on every task its
//! groups name.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};
use std_msgs::msg::Int32;

pub struct Chain1Head;

impl Component for Chain1Head {
    const NAME: &'static str = "chain1_head";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("chain1_head"))?;
        node.callback_group("chain1")?;
        let mid = node.create_publisher_for_topic::<Int32>("/chain1/mid")?;
        let _t = node.create_timer_for_callback_name("on_head", TimerDuration::from_millis(50))?;
        node.callback_for_name("on_head").publishes_entity(&mid)?;
        Ok(())
    }
}

impl ExecutableNode for Chain1Head {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() != "on_head" {
            return;
        }
        let data = (nros::time::now_us() / 1000) as i32;
        if let Err(e) = ctx.publish_to_topic::<Int32, 8>("/chain1/mid", &Int32 { data }) {
            log::error!("chain1_head: publish to /chain1/mid FAILED: {e:?}");
        }
    }
}

nros::node!(Chain1Head);
