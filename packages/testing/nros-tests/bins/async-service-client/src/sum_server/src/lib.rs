//! Answers `/add_two_ints`, on the same level as its client.

#![no_std]

use example_interfaces::srv::{AddTwoInts, AddTwoIntsRequest, AddTwoIntsResponse};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};

pub struct SumServer;

impl Component for SumServer {
    const NAME: &'static str = "sum_server";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 1, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("sum_server"))?;
        node.create_service_server_for_name::<AddTwoInts>("/add_two_ints")?;
        Ok(())
    }
}

impl ExecutableNode for SumServer {
    type State = ();
    const HAS_TICK: bool = false;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, _callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if let Ok(req) = ctx.message::<AddTwoIntsRequest>() {
            let sum = req.a + req.b;
            if let Err(e) = ctx.reply::<AddTwoIntsResponse, 64>(&AddTwoIntsResponse { sum }) {
                log::error!("sum_server: reply failed: {e:?}");
            }
        }
    }
}

nros::node!(SumServer);
