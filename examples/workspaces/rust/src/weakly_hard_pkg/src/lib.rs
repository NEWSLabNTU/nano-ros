//! A weakly-hard control step: a 20 Hz timer whose contract tolerates one
//! missed 10 ms deadline in any four jobs (`miss_window.contract.yaml`).
//!
//! Each job publishes its number on `/step`, the path's output: a contract
//! path that states a latency names the endpoint the latency ends at.
//!
//! It overruns on purpose: jobs 3 and 5 of every eight spin for 20 ms, so two
//! of the four jobs 2 to 5 miss and the executor's miss window reports
//! `miss-window-runtime` on job 5. Each overrun logs `WH_OVERRUN <job>`.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TimerDuration,
};

use std_msgs::msg::UInt32;

/// The period the contract's 20 Hz states.
pub const PERIOD_US: u64 = 50_000;

/// How long an overrunning job spins: twice its 10 ms deadline.
pub const OVERRUN_US: u64 = 20_000;

/// Whether job `n` (counting from 0) overruns.
pub const fn overruns(n: u32) -> bool {
    matches!(n % 8, 3 | 5)
}

/// The 20 Hz step.
pub struct WeaklyHard;

impl Component for WeaklyHard {
    const NAME: &'static str = "wh";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("wh"))?;
        node.callback_group("main")?;
        let step = node.create_publisher_for_topic::<UInt32>("/step")?;
        let _timer =
            node.create_timer_for_callback_name("on_step", TimerDuration::from_micros(PERIOD_US))?;
        node.callback_for_name("on_step").publishes_entity(&step)?;
        Ok(())
    }
}

impl ExecutableNode for WeaklyHard {
    /// Jobs run so far.
    type State = u32;
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(jobs: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() != "on_step" {
            return;
        }
        let n = *jobs;
        *jobs = n.wrapping_add(1);
        if overruns(n) {
            log::info!("WH_OVERRUN {}", n);
            let start = nros::time::now_us();
            while nros::time::now_us() < start + OVERRUN_US {
                core::hint::spin_loop();
            }
        }
        let _ = ctx.publish_to_topic::<UInt32, 16>("/step", &UInt32 { data: n });
    }
}

nros::node!(WeaklyHard);
