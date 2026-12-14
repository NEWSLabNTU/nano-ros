//! The tail of chain2, one of two unrelated chains on one core (RFC-0154 D9, D6).
//!
//! Forwards each sample on `/chain2/mid` to `/chain2/out` unchanged.
//! Each chain's two nodes run under callback group `chain2`, which the bringup
//! binds to task `chain2`: `merges_bringup` puts both chains' tasks on one
//! core with no reservation, `reserved_bringup` gives each a budget per period.
//! A node holds one group, because a node is registered on every task its
//! groups name.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::Int32;

pub struct Chain2Tail;

impl Component for Chain2Tail {
    const NAME: &'static str = "chain2_tail";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("chain2_tail"))?;
        node.callback_group("chain2")?;
        let out = node.create_publisher_for_topic::<Int32>("/chain2/out")?;
        let _s = node.create_subscription_for_callback_name::<Int32>("on_tail", "/chain2/mid")?;
        node.callback_for_name("on_tail").publishes_entity(&out)?;
        Ok(())
    }
}

impl ExecutableNode for Chain2Tail {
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
        if let Err(e) = ctx.publish_to_topic::<Int32, 8>("/chain2/out", &Int32 { data }) {
            log::error!("chain2_tail: publish to /chain2/out FAILED: {e:?}");
        }
    }
}

nros::node!(Chain2Tail);
