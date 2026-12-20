//! The urgent level of the pass-tail handoff measurement: a 10 ms timer that
//! records its own worst lateness, which is how long it waited for the
//! executor's lock while a less urgent level ran its pass tail.
//!
//! Every [`REPORT_EVERY`] ticks it logs
//! `pass-tail handoff: urgent worst wait <us> us over <n> ticks`, which the
//! e2e test reads.

// GitHub #6820.

#![no_std]

use core::sync::atomic::{AtomicU32, Ordering};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};

/// How many ticks between two report lines.
pub const REPORT_EVERY: i32 = 500;

static WORST_US: AtomicU32 = AtomicU32::new(0);

pub struct Urgent;

impl Component for Urgent {
    const NAME: &'static str = "urgent";

    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("urgent"))?;
        node.callback_group("urgent")?;
        let _t =
            node.create_timer_for_callback_name("on_urgent", TimerDuration::from_millis(10))?;
        Ok(())
    }
}

impl ExecutableNode for Urgent {
    /// Ticks so far.
    type State = i32;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() != "on_urgent" {
            return;
        }
        if let Some(info) = ctx.timer_info() {
            let late_us = u32::try_from(info.lateness_ns() / 1000).unwrap_or(u32::MAX);
            WORST_US.fetch_max(late_us, Ordering::Relaxed);
        }
        *state = state.wrapping_add(1);
        if *state % REPORT_EVERY == 0 {
            log::info!(
                "pass-tail handoff: urgent worst wait {} us over {} ticks",
                WORST_US.load(Ordering::Relaxed),
                *state
            );
        }
    }
}

nros::node!(Urgent);
