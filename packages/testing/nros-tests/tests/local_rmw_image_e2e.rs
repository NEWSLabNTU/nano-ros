//! One image on the local-only backend (`rmw = "local"`): `bins/local-rmw-image`
//! boots one node that publishes to its own subscription and calls its own
//! service. The subscription's line and the call's result can only come from
//! the backend's in-image delivery, and the process holds no socket at all,
//! checked on the running process rather than trusted from its configuration.
//!
//! The same image runs on mps2-an385-freertos under QEMU, built transport-less
//! (no lwIP, no LAN9118 driver) and booted with no network device, so the
//! executor's own delivery is the only path the data can take.
// GitHub #7695.

use nros_tests::{
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, build_local_rmw_image,
        build_local_rmw_image_freertos, is_qemu_available,
    },
    output,
};
use std::{process::Command, time::Duration};

/// Variables that could point the image at a router; removed, so nothing but
/// the image itself can deliver.
const ROUTER_CARRIERS: &[&str] = &[
    "NROS_LOCATOR",
    "ZENOH_SESSION_CONFIG_URI",
    "ZENOH_CONFIG_OVERRIDE",
    "NROS_SESSION_MODE",
];

#[test]
fn a_local_image_delivers_pubsub_and_a_service_call_with_no_socket() {
    let entry = build_local_rmw_image()
        .map(|p| p.to_path_buf())
        .require("the local-rmw-image fixture");

    let mut cmd = Command::new(entry);
    for var in ROUTER_CARRIERS {
        cmd.env_remove(var);
    }
    cmd.env("RUST_LOG", "info")
        .env("NROS_ENTRY_SPIN_MS", "20000")
        .env("NROS_ENTRY_SPIN_STEP_MS", "10");
    let mut image = ManagedProcess::spawn_image(cmd, "local-image").expect("spawn the local image");

    let mut seen = String::new();
    for (marker, what) in [
        (
            output::SERVICE_RESULT_PREFIX,
            "the node's call to its own /add_two_ints server never completed on the local backend",
        ),
        (
            output::LISTENER_LOG_PREFIX,
            "the node's subscription never received its own /count sample on the local backend",
        ),
    ] {
        if seen.contains(marker) {
            continue;
        }
        match image.wait_for_output_pattern(marker, Duration::from_secs(20)) {
            Ok(out) => seen.push_str(&out),
            Err(e) => {
                image.kill();
                panic!("{what}: {e}\nOutput so far:\n{seen}");
            }
        }
    }
    let pid = image.handle_mut().id();
    let sockets = sockets_of(pid);
    image.kill();
    assert!(
        sockets.is_empty(),
        "an image on the local backend holds sockets {sockets:?}; it must need none. \
         Output:\n{seen}"
    );
    // The tutorial request is 2 + 3; the server computes the sum.
    let expected = output::service_result_line(5);
    assert!(
        seen.contains(expected.as_str()),
        "expected the server-computed result line {expected:?}, got:\n{seen}"
    );
}

#[test]
fn a_transport_less_freertos_image_delivers_on_qemu_with_no_network_device() {
    // Scope before probes: a lane with no FreeRTOS coordinate deselects here.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::FreertosMps2],
        "the local-only image on mps2-an385-freertos",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    let bin = build_local_rmw_image_freertos()
        .map(|p| p.to_path_buf())
        .require("the local-rmw-image-freertos fixture");

    // `-nic none`: the LAN9118 has no peer, so nothing outside the image can
    // carry a sample even if the image tried.
    let mut qemu = QemuProcess::start_mps2_an385_on(&bin, "none")
        .expect("boot the local image under QEMU MPS2-AN385");
    let mut seen = String::new();
    for (marker, what) in [
        (
            output::SERVICE_RESULT_PREFIX,
            "the node's call to its own /add_two_ints server never completed on target",
        ),
        (
            output::LISTENER_LOG_PREFIX,
            "the node's subscription never received its own /count sample on target",
        ),
    ] {
        if !seen.contains(marker) {
            seen.push_str(&qemu.collect_until(marker, Duration::from_secs(30)));
        }
        if !seen.contains(marker) {
            qemu.kill();
            panic!("{what}. Output:\n{seen}");
        }
    }
    qemu.kill();
    // The board's transport-less form says so at boot; the networked form
    // brings up lwIP instead.
    assert!(
        !seen.contains("Initializing LAN9118"),
        "the image brought up the network stack; a local image must link none. \
         Output:\n{seen}"
    );
    let expected = output::service_result_line(5);
    assert!(
        seen.contains(expected.as_str()),
        "expected the server-computed result line {expected:?}, got:\n{seen}"
    );
}

/// Every socket process `pid` holds, from its `/proc` fd links. An unreadable
/// `/proc` is an unmet precondition, never an empty answer.
fn sockets_of(pid: u32) -> Vec<String> {
    let fd_dir = format!("/proc/{pid}/fd");
    let fds = std::fs::read_dir(&fd_dir)
        .unwrap_or_else(|e| nros_tests::unmet!("cannot read {fd_dir}: {e}"));
    fds.filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .map(|l| l.to_string_lossy().into_owned())
        .filter(|l| l.starts_with("socket:["))
        .collect()
}

/// RFC-0051 §7c — the cells this file answers. Fixture-free.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::LocalRmwImage,
        &[
            (P::Linux, L::Rust, R::Local, W::Pubsub, K::Example),
            (P::FreertosMps2, L::Rust, R::Local, W::Pubsub, K::Example),
        ],
    );
}
