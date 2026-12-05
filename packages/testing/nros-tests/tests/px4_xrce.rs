//! PX4 XRCE-DDS companion tests — Phase 233.4 (RFC-0039 Track B).
//!
//! Exercises the `px4_msgs` round-trip over a real `MicroXRCEAgent`. The
//! `px4-stub` example, in loopback mode, publishes `VehicleOdometry` on
//! `/fmu/out/vehicle_odometry` and subscribes its own topic in the same XRCE
//! session — a single-session pub+sub matches intra-participant, so the full
//! serialize → agent → deserialize round-trip flows against a *bare* agent.
//!
//! The companion ↔ PX4 cross-session receive is NOT covered here: it hits an
//! `nros-rmw-xrce` bug where a session holding both a publisher and a
//! subscriber starves the subscriber (independent of agent/type) — see
//! `docs/issues/0026-px4-xrce-bare-agent-type-matching.md`. This loopback test
//! uses pub+sub on the **same** topic, which matches intra-participant and so
//! sidesteps that bug while still exercising the px4_msgs CDR + QoS + XRCE path.
//!
//! Prerequisites:
//!   just build-xrce-agent   # or `nros setup` provisions MicroXRCEAgent
//!   just px4 build-fixtures  # builds the px4-stub binary to target-xrce/

use std::{path::PathBuf, process::Command, time::Duration};

use nros_tests::fixtures::{
    ManagedProcess, XrceAgent, px4_companion_binary, px4_stub_binary, require_xrce_agent,
    wait_for_xrce_client_ready,
};
use rstest::rstest;

/// The px4-stub in loopback mode round-trips `px4_msgs/VehicleOdometry`
/// through the agent and receives its own samples back.
#[rstest]
fn test_px4_msgs_roundtrip_over_agent(px4_stub_binary: PathBuf) {
    require_xrce_agent();

    let agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();
    let domain = nros_tests::unique_ros_domain_id().to_string();

    let mut cmd = Command::new(&px4_stub_binary);
    cmd.env("NROS_LOCATOR", &addr)
        .env("ROS_DOMAIN_ID", &domain)
        .env("PX4_STUB_LOOPBACK", "1")
        .env("PX4_STUB_TICKS", "200")
        .env("RUST_LOG", "info");
    let mut stub =
        ManagedProcess::spawn_image(cmd, "px4-stub-loopback").expect("Failed to start px4-stub");

    // Require several round-tripped samples — proves the px4_msgs CDR + the
    // px4() QoS profile + the XRCE pub/sub path work end-to-end over the agent.
    stub.wait_for_output_count("loopback rx[", 5, Duration::from_secs(30))
        .expect("px4-stub did not round-trip 5 VehicleOdometry samples through the agent");
}

/// Cross-session companion ↔ PX4-stub: the companion subscribes
/// `/fmu/out/vehicle_odometry` *and* publishes `/fmu/in/offboard_control_mode`
/// in one session while the stub (separate session) streams odometry. This is
/// the real companion shape — a mixed-direction (reader+writer) node receiving
/// from a separate publisher across the agent.
///
/// Regression guard for issue 0026: before the `drive_io` spin-pacing fix the
/// companion free-ran its spin loop and closed (`DELETE_CLIENT`) before DDS
/// discovery completed, so it never received. With the fix it receives
/// reliably.
#[rstest]
fn test_px4_companion_cross_session_receive(
    px4_companion_binary: PathBuf,
    px4_stub_binary: PathBuf,
) {
    require_xrce_agent();

    let mut agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();
    let domain = nros_tests::unique_ros_domain_id().to_string();

    // Companion (subscriber+publisher) up first so its datareader is requested
    // before the stub's writer comes online.
    let mut comp_cmd = Command::new(&px4_companion_binary);
    comp_cmd
        .env("NROS_LOCATOR", &addr)
        .env("ROS_DOMAIN_ID", &domain)
        .env("PX4_COMPANION_TICKS", "400")
        .env("RUST_LOG", "info");
    let mut companion =
        ManagedProcess::spawn_image(comp_cmd, "px4-companion").expect("Failed to start companion");
    // Issue 3071 — wait on the companion's own XRCE session outcome. This was
    // a fixed 20 s whose result was discarded, so a companion that never got
    // a session read later as an odometry regression.
    wait_for_xrce_client_ready(&mut companion, &mut agent, "companion wired")
        .expect("the PX4 companion did not finish its XRCE setup");
    std::thread::sleep(Duration::from_secs(2));

    let mut stub_cmd = Command::new(&px4_stub_binary);
    stub_cmd
        .env("NROS_LOCATOR", &addr)
        .env("ROS_DOMAIN_ID", &domain)
        .env("PX4_STUB_TICKS", "400");
    let _stub =
        ManagedProcess::spawn_image(stub_cmd, "px4-stub").expect("Failed to start px4-stub");

    companion
        .wait_for_output_count("odometry:", 5, Duration::from_secs(40))
        .expect(
            "companion did not receive /fmu/out/vehicle_odometry — regression of the \
             issue-0026 spin-pacing fix (pub+sub node closing before DDS discovery)",
        );
}

/// RFC-0051 §7c (phase-511) — the cases this file runs are exactly the
/// cells `matrix::consumer_of` assigns to it. Fixture-free: a cell added,
/// retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::Px4Xrce,
        &[(P::Px4, L::Rust, R::Xrce, W::Pubsub, K::Example)],
    );
}
