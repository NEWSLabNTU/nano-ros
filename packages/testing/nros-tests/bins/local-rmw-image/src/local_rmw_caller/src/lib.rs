//! The client half of `local_rmw_image` (GitHub #7695): calls
//! `/add_two_ints`, served by the `loopback` node in the same image, until
//! one call succeeds. Prints `Result of add_two_ints: 5` once.

#![no_std]

use example_interfaces::srv::{AddTwoInts, AddTwoIntsRequest, AddTwoIntsResponse};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TickCtx, TimerDuration,
};

pub struct Caller;

impl Component for Caller {
    const NAME: &'static str = "caller";

    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 1, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("caller"))?;
        let _client = node.create_service_client_for_name::<AddTwoInts>("/add_two_ints")?;
        let _timer =
            node.create_timer_for_callback_name("issue_call", TimerDuration::from_millis(100))?;
        Ok(())
    }
}

pub struct State {
    pending: bool,
    done: bool,
}

impl ExecutableNode for Caller {
    type State = State;

    fn init() -> Self::State {
        State {
            pending: false,
            done: false,
        }
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() == "issue_call" && !state.done {
            state.pending = true;
        }
    }

    fn tick(state: &mut Self::State, ctx: &mut TickCtx<'_>) {
        if !state.pending || state.done {
            return;
        }
        state.pending = false;
        if let Ok(false) = ctx.service_is_ready_for_name("/add_two_ints") {
            return;
        }
        let req = AddTwoIntsRequest { a: 2, b: 3 };
        match ctx
            .call_for_name::<AddTwoIntsRequest, AddTwoIntsResponse, 64, 64>("/add_two_ints", &req)
        {
            Ok(reply) => {
                log::info!("Result of add_two_ints: {}", reply.sum);
                state.done = true;
            }
            Err(e) => log::info!("Service call failed, retrying: {:?}", e),
        }
    }
}

nros::node!(Caller);
