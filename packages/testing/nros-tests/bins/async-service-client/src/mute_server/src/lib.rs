//! Serves `/mute` and never answers, so a client waits for its whole timeout.

#![no_std]

use example_interfaces::srv::AddTwoInts;
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};

pub struct MuteServer;

impl Component for MuteServer {
    const NAME: &'static str = "mute_server";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 1, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("mute_server"))?;
        node.create_service_server_for_name::<AddTwoInts>("/mute")?;
        Ok(())
    }
}

impl ExecutableNode for MuteServer {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, _callback: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {
        log::info!("mute_server: request received, not answered");
    }
}

nros::node!(MuteServer);
