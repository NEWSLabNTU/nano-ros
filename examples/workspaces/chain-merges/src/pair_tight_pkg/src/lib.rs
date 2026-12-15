//! The same-rate approximate pair BELOW M4's bound (RFC-0154 D9, rules M3 and M4).
//!
//! The same two inputs as `pair` with a 20 ms window, below T/2 + 2 ticks = 52 ms: two
//! sources with no stated phase may never come within it, so the analysis
//! reports the matched rate as unguaranteed. On one host they usually do.
//!
//! An approximate-time fan-in: each arrival on `/pair/a` or `/pair/b` is
//! matched against the latest unmatched sample of the other input, and a pair
//! whose stamps differ by at most 20 ms is published on `/pair/fused_tight` with the
//! older stamp (the pair's data age). nano-ros has no synchroniser, so the
//! node matches in its own state; the contract states the policy
//! (`sync: { policy: approximate, max_interval: 20ms }`).

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::Int32;

/// The match window, as the contract's `sync.max_interval` states it.
const WINDOW_MS: i32 = 20;

pub struct PairTight;

impl Component for PairTight {
    const NAME: &'static str = "pair_tight";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("pair_tight"))?;
        node.callback_group("merges")?;
        let fused = node.create_publisher_for_topic::<Int32>("/pair/fused_tight")?;
        let _a = node.create_subscription_for_callback_name::<Int32>("on_a", "/pair/a")?;
        let _b = node.create_subscription_for_callback_name::<Int32>("on_b", "/pair/b")?;
        node.callback_for_name("on_a").publishes_entity(&fused)?;
        node.callback_for_name("on_b").publishes_entity(&fused)?;
        Ok(())
    }
}

/// The latest unmatched stamp of each input, `None` once matched.
#[derive(Default)]
pub struct Pending {
    a: Option<i32>,
    b: Option<i32>,
}

impl ExecutableNode for PairTight {
    type State = Pending;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        Pending::default()
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let Ok(msg) = ctx.message::<Int32>() else {
            return;
        };
        let (mine, other) = match callback.as_str() {
            "on_a" => (&mut state.a, state.b),
            "on_b" => (&mut state.b, state.a),
            _ => return,
        };
        *mine = Some(msg.data);
        let Some(other) = other else {
            return;
        };
        if msg.data.wrapping_sub(other).abs() > WINDOW_MS {
            return;
        }
        let age = if msg.data.wrapping_sub(other) < 0 {
            msg.data
        } else {
            other
        };
        state.a = None;
        state.b = None;
        match ctx.publish_to_topic::<Int32, 8>("/pair/fused_tight", &Int32 { data: age }) {
            Ok(()) => {}
            Err(e) => log::error!("pair_tight: publish to /pair/fused_tight FAILED: {e:?}"),
        }
    }
}

nros::node!(PairTight);
