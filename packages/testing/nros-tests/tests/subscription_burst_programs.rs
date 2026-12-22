//! Four messages published together reach a compiled subscription promptly:
//! C and C++ over zenoh (GitHub #7448), Rust over Cyclone DDS (GitHub #7452).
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
//! `bins/subscription-burst-rust` (row `subscription-burst-rust-cyclonedds`)
//! does the same over Cyclone DDS with a 2 s budget, for a message-info
//! subscription of depth 4 and a plain one of depth 1 and 4. Cyclone's reader
//! keeps only the last message at depth 1, so that case waits for one. Without
//! the fix the message-info case delivered at 0.1, 2.1, 4.1 and 6.1 s.
//!
//! Before the fix the level parked with messages still queued, and the
//! programs delivered at 0, 0, 4 and 4 s (C) and 0, 4, 8 and 12 s (C++). The
//! in-process cases over every registration call are
//! `subscription_backlog.rs`.
//!
//! ## Prerequisites
//!
//! - the three rows (`just build-test-fixtures lane=linux`)
//! - `zenohd`, for the C and C++ programs
//!
//! Run with: `cargo nextest run -p nros-tests --test subscription_burst_programs`

use std::{path::Path, process::Command, time::Duration};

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
    let mut cmd = Command::new(&bin);
    cmd.env("NROS_LOCATOR", router.locator());
    run(&bin, cmd)
}

/// Run `cmd` (the program at `bin`) on a domain of its own, and its `BURST`
/// line, which must say PROMPT.
fn run(bin: &Path, mut cmd: Command) -> String {
    let binary = bin
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut child = cmd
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

/// The Rust program over Cyclone DDS: `road` is `info` or `plain`, `depth`
/// the subscription's history depth, `want` how many messages it can hold.
fn cyclone_burst(road: &str, depth: u32, want: usize) {
    let bin = fixtures::build_subscription_burst_rust_cyclonedds()
        .require("prebuilt subscription-burst-rust-cyclonedds");
    let mut cmd = Command::new(&bin);
    cmd.env("NROS_BURST_ROAD", road)
        .env("NROS_BURST_DEPTH", depth.to_string());
    nros_tests::dds_isolation::apply_cyclone_config(&mut cmd);
    let line = run(&bin, cmd);
    assert!(
        line.starts_with(&format!("rust-{road}-d{depth} got={want} ")),
        "{line}"
    );
}

/// A Rust callback that takes a `MessageInfo`, over Cyclone: all four
/// within 1 s.
#[test]
fn a_cyclone_message_info_subscription_gets_a_burst_without_a_park_between() {
    cyclone_burst("info", 4, 4);
}

/// A plain Rust subscription of depth 4, over Cyclone: all four within 1 s.
#[test]
fn a_cyclone_subscription_of_depth_four_gets_a_burst_without_a_park_between() {
    cyclone_burst("plain", 4, 4);
}

/// A plain Rust subscription of depth 1, over Cyclone: the one message its
/// reader keeps, within 1 s.
#[test]
fn a_cyclone_subscription_of_depth_one_gets_the_last_of_a_burst_promptly() {
    cyclone_burst("plain", 1, 1);
}
