//! A weakly-hard callback's miss window, from the contract to a running image.
//!
//! `linux_miss_window_entry` (`examples/workspaces/rust`, `miss_window_bringup`)
//! boots `wh`: a 20 Hz timer whose contract states a 10 ms deadline and
//! `miss: { max: 1, in: 4 }`. `nros::main!` reads that from the image's model
//! and bakes the callback's miss window into the entry, which installs it
//! before the node registers. The node overruns jobs 3 and 5 of every eight
//! (20 ms each), so two of the four jobs 2 to 5 miss and the executor reports
//! `miss-window-runtime` for `/wh/on_step` on job 5, its log floor printing
//! `contract violation: miss-window-runtime /wh/on_step missed=2 tolerated=1`.
//!
//! `linux_miss_window_entry` in `examples/workspaces/violation-cpp`
//! (`miss_window_bringup`) is the same node as a C++ component: the generated
//! C++ entry bakes the miss window and installs it through
//! `nros_cpp_install_miss_windows`, and the same line is asserted. So is it
//! for `examples/workspaces/c`'s `miss_window_bringup`, a typed C component
//! with an rclc timer, through the generated C entry.
//!
//! Asserted: that line, naming the callback and the contract's `m`, after the
//! second overrun. Not asserted: that the window stays quiet between the
//! planted overruns. On a loaded host an ordinary job can also respond past
//! 10 ms, and the window counts that as the miss it is; the quiet half is
//! the executor's unit tests' (`a_window_with_m_misses_is_not_reported`).
//!
//! Run with: `cargo nextest run -p nros-tests --test miss_window_e2e`

use std::{process::Command, time::Duration};

use nros_tests::{
    fixtures::{
        ManagedProcess, RequireFixture, ZenohRouter, build_native_workspace_c_miss_window_entry,
        build_native_workspace_cpp_miss_window_entry,
        build_native_workspace_rust_miss_window_entry, require_zenohd, zenohd_unique,
    },
    output::{CONTRACT_VIOLATION_LOG_PREFIX, RULE_MISS_WINDOW_RUNTIME, WEAKLY_HARD_OVERRUN_PREFIX},
};
use rstest::rstest;

type Build = fn() -> nros_tests::TestResult<&'static std::path::Path>;

#[rstest]
#[case::rust(build_native_workspace_rust_miss_window_entry as Build, "Rust")]
#[case::cpp(build_native_workspace_cpp_miss_window_entry as Build, "C++")]
#[case::c(build_native_workspace_c_miss_window_entry as Build, "C")]
fn a_contract_miss_tolerance_is_monitored_on_a_generated_image(
    zenohd_unique: ZenohRouter,
    #[case] build: Build,
    #[case] lang: &str,
) {
    require_zenohd();
    let entry = build()
        .map(|p| p.to_path_buf())
        .require(&format!("weakly-hard miss window entry ({lang})"));

    let mut cmd = Command::new(entry);
    cmd.env("RUST_LOG", "info")
        .env("NROS_LOCATOR", zenohd_unique.locator())
        .env("NROS_SESSION_MODE", "client")
        .env(
            "ROS_DOMAIN_ID",
            nros_tests::unique_ros_domain_id().to_string(),
        )
        .env("NROS_ENTRY_SPIN_MS", "10000");
    let mut image =
        ManagedProcess::spawn_image(cmd, "miss-window").expect("spawn the miss window image");

    // Two planted overruns inside one window of four: the second is job 5,
    // about 250 ms after the first job.
    let (out, why) =
        image.collect_until_count(WEAKLY_HARD_OVERRUN_PREFIX, 2, Duration::from_secs(20));
    assert!(
        out.matches(WEAKLY_HARD_OVERRUN_PREFIX).count() >= 2,
        "the node never overran twice, so nothing was planted: {}\n{out}",
        why.unwrap_or_default()
    );
    let wanted = format!("{CONTRACT_VIOLATION_LOG_PREFIX}{RULE_MISS_WINDOW_RUNTIME} /wh/on_step");
    let mut seen = out;
    if !seen.contains(&wanted) {
        let (more, why) = image.collect_until_count(&wanted, 1, Duration::from_secs(10));
        seen.push_str(&more);
        assert!(
            seen.contains(&wanted),
            "two misses inside four jobs were not reported as `{wanted}`: {}\n{seen}",
            why.unwrap_or_default()
        );
    }
    image.kill();

    let line = seen
        .lines()
        .find(|l| l.contains(&wanted))
        .expect("the line just found");
    assert!(
        line.contains("tolerated=1"),
        "the report must name the contract's m (max: 1): {line}"
    );
    let missed: u32 = line
        .split("missed=")
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no `missed=` count in: {line}"));
    assert!(missed >= 2, "a report needs more than m=1 misses: {line}");
}
