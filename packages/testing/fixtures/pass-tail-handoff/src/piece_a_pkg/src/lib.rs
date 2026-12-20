//! One piece of the less urgent level's pass tail in the pass-tail handoff
//! measurement: a 100 ms timer, and a tick that runs for [`TICK_US`] after
//! it. With two such components the level's tail has two pieces.

// GitHub #6820.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TickCtx, TimerDuration,
};

/// How long the tick runs, µs: one piece of the tail.
pub const TICK_US: u64 = 20_000;

pub struct PieceA;

impl Component for PieceA {
    const NAME: &'static str = "piece_a";

    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("piece_a"))?;
        node.callback_group("piece_a")?;
        let _t =
            node.create_timer_for_callback_name("on_piece_a", TimerDuration::from_millis(100))?;
        Ok(())
    }
}

impl ExecutableNode for PieceA {
    type State = ();
    const HAS_TICK: bool = true;

    fn init() -> Self::State {}

    fn on_callback(_state: &mut Self::State, _callback: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}

    fn tick(_state: &mut Self::State, _ctx: &mut TickCtx<'_>) {
        let t0 = nros::time::now_us();
        while nros::time::now_us().saturating_sub(t0) < TICK_US {
            core::hint::spin_loop();
        }
    }
}

nros::node!(PieceA);
