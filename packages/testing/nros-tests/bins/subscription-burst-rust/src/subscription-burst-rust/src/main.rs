//! GitHub #7452: four messages published together reach a subscription over
//! Cyclone DDS within 1 s, though the executor spins with a 2 s budget.
//!
//! `NROS_BURST_ROAD` picks the registration: `info` (a callback that takes a
//! `MessageInfo`, which takes one message a pass) or `plain`. `NROS_BURST_DEPTH`
//! is the subscription's history depth. A reader of depth 1 keeps only the last
//! message of the burst, so the program waits for as many messages as the
//! depth holds, at most four.
//!
//! Prints one line, `BURST rust-<road>-d<depth> got=<n> <seconds>... s ->
//! PROMPT` or `-> LATE`, and exits 0 only when PROMPT. Without the #7448 fix
//! a message-info subscription of depth 4 delivered at 0.1, 2.1, 4.1 and
//! 6.1 s.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use nros::prelude::*;
use std_msgs::msg::Int32;

const BURST: usize = 4;
const BUDGET: Duration = Duration::from_secs(2);
const BOUND: Duration = Duration::from_secs(1);
const TOPIC: &str = "/subscription_burst_rust";

fn main() {
    nros_board_linux::register_linked_rmw();
    let info = match std::env::var("NROS_BURST_ROAD").as_deref() {
        Ok("info") => true,
        Ok("plain") => false,
        other => panic!("NROS_BURST_ROAD must be `info` or `plain`, not {other:?}"),
    };
    let depth: u32 = std::env::var("NROS_BURST_DEPTH")
        .ok()
        .and_then(|d| d.parse().ok())
        .filter(|d| *d > 0)
        .expect("NROS_BURST_DEPTH must be a positive count");
    let want = BURST.min(depth as usize);

    let ctx = nros::init().expect("nros::init failed");
    let cfg = ctx.config("subscription_burst_rust");
    let mut executor: Executor = Executor::open(&cfg).expect("Failed to open session");
    let nid = executor
        .node_builder("subscription_burst_rust")
        .build()
        .expect("Failed to build node");

    let start: Arc<Mutex<Option<Instant>>> = Arc::default();
    let late: Arc<Mutex<Vec<Duration>>> = Arc::default();
    let record = {
        let (start, late) = (start.clone(), late.clone());
        move || {
            if let Some(t0) = *start.lock().unwrap() {
                late.lock().unwrap().push(t0.elapsed());
            }
        }
    };
    let qos = QoSProfile {
        depth,
        ..QoSProfile::default()
    };
    let mut node = executor.node_mut(nid);
    let publisher = node
        .create_publisher::<Int32>(TOPIC)
        .expect("Failed to create publisher");
    let sub = node.subscription(TOPIC).typed::<Int32>().qos(qos);
    if info {
        sub.message_info()
            .build(move |_: &Int32, _: Option<&nros::MessageInfo>| record())
            .map(|_| ())
    } else {
        sub.build(move |_: &Int32| record()).map(|_| ())
    }
    .expect("Failed to add subscription");

    // Let discovery match the reader to the writer before the burst.
    for _ in 0..100 {
        executor.spin_once(Duration::from_millis(10));
    }
    *start.lock().unwrap() = Some(Instant::now());
    for n in 0..BURST {
        publisher
            .publish(&Int32 { data: n as i32 })
            .expect("publish");
    }
    let t0 = start.lock().unwrap().expect("set above");
    while late.lock().unwrap().len() < want && t0.elapsed() < BUDGET * 4 {
        executor.spin_once(BUDGET);
    }

    let late = late.lock().unwrap().clone();
    let ok = late.len() == want && late.iter().all(|d| *d < BOUND);
    let times: Vec<String> = late
        .iter()
        .map(|d| format!("{:.3}", d.as_secs_f64()))
        .collect();
    println!(
        "BURST rust-{}-d{depth} got={} {} s -> {}",
        if info { "info" } else { "plain" },
        late.len(),
        times.join(" "),
        if ok { "PROMPT" } else { "LATE" }
    );
    std::process::exit(if ok { 0 } else { 3 });
}
