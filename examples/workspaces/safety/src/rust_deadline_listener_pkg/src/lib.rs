//! A listener whose contract reacts to a missed requested deadline.
//!
//! It subscribes to `/chatter` with a plain subscription. Its contract states
//! the subscription's `qos.deadline` and an `on_violation` reaction,
//! `on_chatter_lost`, detected by that deadline (`mechanism: qos`). The image
//! keeps the deadline from the contract: nothing here registers it. When the
//! talker stops, `on_chatter_lost` runs once per silent deadline period, with
//! the count read from `ctx.deadline_missed()`.
#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::String as StringMsg;

pub struct DeadlineListener;

impl Component for DeadlineListener {
    const NAME: &'static str = "deadline_listener";

    // The cell registries this class fills, exactly: (publishers, service
    // servers, service clients, action clients, action servers).
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("deadline_listener"))?;
        node.create_subscription_for_callback_name::<StringMsg>("on_chatter", "/chatter")?;
        log::info!("Deadline subscriber created for topic: /chatter");
        Ok(())
    }
}

impl ExecutableNode for DeadlineListener {
    type State = u32;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_chatter" => {
                if ctx.message::<StringMsg>().is_ok() {
                    *state = state.wrapping_add(1);
                    log::info!("[{}] Received on /chatter", *state);
                }
            }
            "on_chatter_lost" => {
                if let Some(s) = ctx.deadline_missed() {
                    log::info!(
                        "[DEADLINE] missed topic=/chatter total={} change={}",
                        s.total_count,
                        s.total_count_change
                    );
                }
            }
            _ => {}
        }
    }
}

nros::node!(DeadlineListener);
