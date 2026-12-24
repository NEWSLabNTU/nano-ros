//! GitHub #7640 fixture — the listener: subscribes `/chatter` from callback
//! group `listen`, which `system.toml` runs on sched task `listen`, and logs
//! `I heard: [<payload>]` for each sample.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::String as StringMsg;

pub struct Listener;

impl Component for Listener {
    const NAME: &'static str = "listener";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("listener"))?;
        node.callback_group("listen")?;
        let _sub = node.create_subscription_for_topic::<StringMsg>("/chatter")?;
        Ok(())
    }
}

impl ExecutableNode for Listener {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    // The node's one callback is the subscription's.
    fn on_callback(_state: &mut Self::State, _callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if let Ok(msg) = ctx.message::<StringMsg>() {
            log::info!("I heard: [{}]", msg.data);
        }
    }
}

nros::node!(Listener);
