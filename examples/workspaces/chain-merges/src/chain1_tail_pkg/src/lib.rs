//! The tail of chain1, one of two unrelated chains on one core (RFC-0154 D9, D6).
//!
//! Forwards each sample on `/chain1/mid` to `/chain1/out` unchanged.
//! Each chain's two nodes run under callback group `chain1`, which the bringup
//! binds to task `chain1`: `merges_bringup` puts both chains' tasks on one
//! core with no reservation, `reserved_bringup` gives each a budget per period.
//! A node holds one group, because a node is registered on every task its
//! groups name.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::Int32;

pub struct Chain1Tail;

impl Component for Chain1Tail {
    const NAME: &'static str = "chain1_tail";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("chain1_tail"))?;
        node.callback_group("chain1")?;
        let out = node.create_publisher_for_topic::<Int32>("/chain1/out")?;
        let _s = node.create_subscription_for_callback_name::<Int32>("on_tail", "/chain1/mid")?;
        node.callback_for_name("on_tail").publishes_entity(&out)?;
        Ok(())
    }
}

impl ExecutableNode for Chain1Tail {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() != "on_tail" {
            return;
        }
        let Ok(msg) = ctx.message::<Int32>() else {
            return;
        };
        let data = msg.data;
        if let Err(e) = ctx.publish_to_topic::<Int32, 8>("/chain1/out", &Int32 { data }) {
            log::error!("chain1_tail: publish to /chain1/out FAILED: {e:?}");
        }
    }
}

nros::node!(Chain1Tail);
