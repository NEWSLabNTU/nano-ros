//! E2E fault-injection talker (cross-process publisher fixture).
//!
//! Publishes `std_msgs/Int32` on `/chatter` every 200 ms, as the safety talker
//! does, and arms the fault named by its one argument (`corrupt`, `repeat`,
//! `reorder` or `loss`) for the sample whose data is [`FAULT_AT`], through the
//! zenoh backend's test-only `e2e_fault` hook. The safety listener's status
//! line for each sample then shows the fault: a CRC failure, a duplicate, a
//! gap then a duplicate, or a gap.
//!
//! Paired with `tests/safety_e2e.rs`.

use log::{error, info};
use nros::prelude::*;
use nros_rmw_zenoh::e2e_fault::{E2eFault, inject_next};
use std_msgs::msg::Int32;

/// The data of the sample the fault is armed for. Late enough that the
/// listener has received samples before it, so its sequence tracker is
/// initialised and the fault is judged against it.
const FAULT_AT: i32 = 10;

fn main() {
    env_logger::init();
    let fault = match std::env::args().nth(1).as_deref() {
        Some("corrupt") => E2eFault::Corrupt,
        Some("repeat") => E2eFault::Repeat,
        Some("reorder") => E2eFault::Reorder,
        Some("loss") => E2eFault::Loss,
        other => {
            eprintln!("usage: e2e-fault-talker corrupt|repeat|reorder|loss (got {other:?})");
            std::process::exit(2);
        }
    };
    nros_rmw_zenoh::register().expect("register zenoh backend");
    info!(
        "nros Native Talker (E2E fault {:?} at data {})",
        fault, FAULT_AT
    );

    let ctx = nros::init().expect("nros::init failed");
    let cfg = ctx.config("talker");
    let mut executor: Executor = Executor::open(&cfg).expect("Failed to open session");
    let publisher = executor
        .create_node("talker")
        .expect("Failed to create node")
        .create_publisher::<Int32>("/chatter")
        .expect("Failed to create publisher");

    let mut count: i32 = 0;
    executor
        .register_timer(nros::TimerDuration::from_millis(200), move || {
            if count == FAULT_AT {
                inject_next("/chatter", fault);
            }
            let msg = Int32 { data: count };
            match publisher.publish(&msg) {
                Ok(()) => info!("Published: {}", count),
                Err(e) => error!("Publish error: {:?}", e),
            }
            count = count.wrapping_add(1);
        })
        .expect("Failed to register publish timer");

    executor.spin(SpinOptions::default()).expect("spin error");
}
