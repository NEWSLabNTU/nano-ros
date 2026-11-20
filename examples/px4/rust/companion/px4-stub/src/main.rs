//! Fake-PX4 XRCE-DDS stub — Phase 233.4 (RFC-0039 Track B).
//!
//! Stands in for PX4's `uxrce_dds_client`: publishes `VehicleOdometry` on
//! `/fmu/out/vehicle_odometry` with the PX4 QoS profile — exactly what a real
//! PX4 advertises — so the companion example can be driven without SITL.
//!
//! ## Loopback (`PX4_STUB_LOOPBACK=1`)
//!
//! Also subscribes its own `/fmu/out/vehicle_odometry` in the *same* XRCE
//! session — the CI self-test of the full `px4_msgs` round-trip
//! (serialize → agent → deserialize) over a real `MicroXRCEAgent`. The
//! cross-session companion receive is covered by
//! `nros-tests::px4_xrce::test_px4_companion_cross_session_receive`.
//!
//! ```bash
//! just xrce agent udp/127.0.0.1:8888    # in the nano-ros checkout
//! NROS_LOCATOR=127.0.0.1:8888 cargo run -p px4-stub                 # drive the companion
//! NROS_LOCATOR=127.0.0.1:8888 PX4_STUB_LOOPBACK=1 cargo run -p px4-stub  # self-test
//! ```
//!
//! Environment:
//!   NROS_LOCATOR      — agent `host:port` (default `127.0.0.1:8888`)
//!   ROS_DOMAIN_ID     — DDS domain (default `0`)
//!   PX4_STUB_TICKS    — publish N samples then exit (default: stream forever)
//!   PX4_STUB_LOOPBACK — also subscribe own topic and count received samples

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use log::info;
use nros::prelude::*;
use px4_msgs::msg::VehicleOdometry;

extern crate nros_platform_cffi as _;

// Phase 248 C6 — force-link the xrce backend (board-less app owns it; no
// `nros/rmw-xrce`). This is the only RMW this example supports, so the
// backend dep (and this force-link) are unconditional (phase-277 W3.b).
#[doc(hidden)]
#[used]
static __FORCE_LINK_XRCE: fn() -> Result<(), nros_rmw_xrce_cffi::RegisterError> =
    nros_rmw_xrce_cffi::register;

fn main() {
    env_logger::init();

    // PX4's default agent port is 8888 (`just xrce agent udp/127.0.0.1:8888`):
    // this program's own default, below `$NROS_LOCATOR` / `$ROS_DOMAIN_ID` /
    // `$NROS_NODE_NAME` in the one reader every nano-ros image resolves
    // through (`nros::env`, RFC-0140 D11). A malformed `$ROS_DOMAIN_ID` stops
    // the start rather than running on domain 0.
    let config = nros::env::resolve_hosted(nros::BootConfig {
        locator: Some("127.0.0.1:8888"),
        node_name: Some("px4_stub"),
        ..Default::default()
    });
    let (locator, domain_id) = (config.locator, config.domain_id);

    info!("PX4 stub: agent={locator} domain={domain_id}");

    let mut executor: Executor = Executor::open(&config).expect("Failed to open XRCE session");

    let nid = executor
        .node_builder(config.node_name)
        .build()
        .expect("Failed to build node");

    // Optional same-session loopback: subscribe our own /fmu/out topic so a
    // host test can assert the px4_msgs round-trip flowed through the agent.
    let rx = Arc::new(AtomicU64::new(0));
    if std::env::var_os("PX4_STUB_LOOPBACK").is_some() {
        let rx_cb = rx.clone();
        executor
            .node_mut(nid)
            .subscription("/fmu/out/vehicle_odometry")
            .typed::<VehicleOdometry>()
            .qos(QoSProfile::px4())
            .build(move |m: &VehicleOdometry| {
                let n = rx_cb.fetch_add(1, Ordering::SeqCst) + 1;
                info!(
                    "loopback rx[{n}]: t={} pos0={:.1}",
                    m.timestamp, m.position[0]
                );
            })
            .expect("Failed to subscribe loopback /fmu/out/vehicle_odometry");
    }

    let odom = executor
        .node_mut(nid)
        .publisher("/fmu/out/vehicle_odometry")
        .qos(QoSProfile::px4())
        .typed::<VehicleOdometry>()
        .build()
        .expect("Failed to advertise /fmu/out/vehicle_odometry");

    info!("publishing VehicleOdometry on /fmu/out/vehicle_odometry");

    let max = std::env::var("PX4_STUB_TICKS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());

    let mut tick: u64 = 0;
    loop {
        let t = tick.wrapping_mul(100_000);
        let f = tick as f32;
        let msg = VehicleOdometry {
            timestamp: t,
            timestamp_sample: t,
            position: [f, f * 2.0, f * 3.0],
            q: [1.0, 0.0, 0.0, 0.0],
            ..Default::default()
        };
        if let Err(e) = odom.publish(&msg) {
            log::warn!("publish vehicle_odometry failed: {e:?}");
        }
        info!("published odometry tick={tick}");
        tick = tick.wrapping_add(1);

        for _ in 0..10u32 {
            executor.spin_once(core::time::Duration::from_millis(10));
        }

        if let Some(max) = max.filter(|&max| tick >= max) {
            info!(
                "tick budget {max} reached, loopback rx={}",
                rx.load(Ordering::SeqCst)
            );
            break;
        }
    }

    let _ = executor.close();
}
