//! A safety listener for an image whose contract carries `/chatter` as E2E
//! companion frames.
//!
//! It subscribes with `create_subscription_for_callback_name_with_safety` and
//! logs, in arrival order, each message with its integrity verdict and each
//! frame the subscription refused (`ctx.refusal()`, a dispatch with no
//! message). The image installs the companion table from its contract before
//! this node registers; nothing here names a Data ID.
#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult,
};
use std_msgs::msg::Int32;

pub struct CompanionListener;

impl Component for CompanionListener {
    const NAME: &'static str = "companion_listener";

    // The cell registries this class fills, exactly: (publishers, service
    // servers, service clients, action clients, action servers).
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("companion_listener"))?;
        node.create_subscription_for_callback_name_with_safety::<Int32>("on_chatter", "/chatter")?;
        log::info!("Safety subscriber created for topic: /chatter");
        Ok(())
    }
}

impl ExecutableNode for CompanionListener {
    type State = u32;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() != "on_chatter" {
            return;
        }
        if let Some(r) = ctx.refusal() {
            log::info!(
                "[SAFETY] REFUSED topic={} reason={:?} refused={}",
                r.topic(),
                r.reason(),
                r.refused_so_far()
            );
            return;
        }
        let Ok(msg) = ctx.message::<Int32>() else {
            return;
        };
        *state = state.wrapping_add(1);
        match ctx.integrity() {
            Some(s) => log::info!(
                "[{}] Received: data={} [SAFETY] INTEGRITY seq_gap={} dup={} crc={}",
                *state,
                msg.data,
                s.gap,
                s.duplicate,
                match s.crc_valid {
                    Some(true) => "ok",
                    Some(false) => "FAIL",
                    None => "n-a",
                },
            ),
            None => log::info!(
                "[{}] Received: data={} [SAFETY] NO-INTEGRITY",
                *state,
                msg.data
            ),
        }
    }
}

nros::node!(CompanionListener);
