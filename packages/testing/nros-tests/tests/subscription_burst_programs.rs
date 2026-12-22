//! Four messages published together reach a compiled C and a compiled C++
//! subscription promptly, over zenoh (GitHub #7448).
//!
//! **Bucket: probe.** The programs are `bins/subscription-burst-{c,cpp}`
//! (rows `subscription-burst-c` and `subscription-burst-cpp`). Each publishes
//! four `std_msgs/Int32` to its own subscription and spins with a 4 s budget,
//! and exits 0 only when every message arrived within 1 s of the first
//! publish:
//!
//! - C: a typed subscription of depth 2, which takes two messages a pass;
//! - C++: a callback that takes a `MessageInfo`, which takes one a pass.
//!
//! Before the fix the level parked with messages still queued, and the
//! programs delivered at 0, 0, 4 and 4 s (C) and 0, 4, 8 and 12 s (C++). The
//! in-process cases over every registration call are
//! `subscription_backlog.rs`.
//!
//! ## Prerequisites
//!
//! - the two rows (`just build-test-fixtures lane=linux`)
//! - `zenohd`
//!
//! Run with: `cargo nextest run -p nros-tests --test subscription_burst_programs`

use std::{process::Command, time::Duration};

use nros_tests::{
    fixtures::{self, RequireFixture, Rmw},
    output,
};

/// How long one program may run: 100 warm-up spins of 10 ms, then at most
/// 20 s of waiting.
const RUN_LIMIT: Duration = Duration::from_secs(40);

/// Run the program of `leaf` against a fresh router, and its `BURST` line.
fn burst(leaf: &str, binary: &str) -> String {
    let bin = fixtures::build_cmake_leaf_rmw(leaf, binary, Rmw::Zenoh)
        .require(&format!("prebuilt {binary}"));
    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let mut child = Command::new(&bin)
        .env("NROS_LOCATOR", router.locator())
        .env(
            "ROS_DOMAIN_ID",
            nros_tests::unique_ros_domain_id().to_string(),
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("run {}: {e}", bin.display()));
    let deadline = std::time::Instant::now() + RUN_LIMIT;
    while child.try_wait().expect("wait").is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("{binary} ran past {RUN_LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().expect("output");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix(output::SUBSCRIPTION_BURST_LINE))
        .unwrap_or_else(|| panic!("{binary}: no `BURST` line\nstdout: {stdout}\nstderr: {stderr}"))
        .to_string();
    assert!(
        out.status.success() && line.ends_with("-> PROMPT"),
        "{binary} exited {:?}: {line}\nstderr: {stderr}",
        out.status
    );
    line
}

/// A typed C subscription of depth 2: all four within 1 s.
#[test]
fn a_c_subscription_gets_a_burst_without_a_park_between() {
    let line = burst(
        "packages/testing/nros-tests/bins/subscription-burst-c",
        "subscription_burst_c",
    );
    assert!(line.starts_with("c got=4 "), "{line}");
}

/// A C++ callback that takes a `MessageInfo`: all four within 1 s.
#[test]
fn a_cpp_message_info_subscription_gets_a_burst_without_a_park_between() {
    let line = burst(
        "packages/testing/nros-tests/bins/subscription-burst-cpp",
        "subscription_burst_cpp",
    );
    assert!(line.starts_with("cpp got=4 "), "{line}");
}
