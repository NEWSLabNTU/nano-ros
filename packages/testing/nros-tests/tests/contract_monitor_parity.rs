//! RFC-0052 / phase-296 W3b.4/.5 — the cross-runtime contract-monitor parity
//! e2e (the W3b.4 + W3b.5 "done-when").
//!
//! A native three-process topology exercises the on-target contract monitors
//! over a real zenoh graph:
//!
//! * `contract-monitor-pub` bakes a `min_rate_hz` publisher contract on
//!   `/cm_header` and publishes a `std_msgs/Header` whose stamp is aged by
//!   `CM_STALE_MS`.
//! * `contract-monitor-sub` bakes a `max_latency_ms` subscriber contract on the
//!   same topic.
//! * both drain their executor's violation ring through the `nros-diagnostics`
//!   reporter and publish `DiagnosticArray` on `/diagnostics`; the
//!   `contract-monitor-diagsink` observer prints one `DIAG rule=<id>` line per
//!   status.
//!
//! Violating config (slow 2 Hz publish < the 10 Hz declared minimum + 2 s
//! stale stamps) must surface BOTH `rate-hierarchy-runtime` (pub side) and
//! `late-take-runtime` (sub side) on `/diagnostics`; the compliant twin (20 Hz,
//! fresh stamps) stays silent while still delivering. The rule ids are the
//! play_launch runtime-enforcement vocabulary (RFC-0050), so the SAME contract
//! reports in the SAME words on the Linux runtime — the cross-runtime parity.
//!
//! ## Why cross-process
//!
//! zenoh-pico does not deliver in-process (see `deployed_native_system_e2e`),
//! and the age monitor can only fire on a message it RECEIVES from another
//! process. So the pub, sub, and diagsink are three separate processes on one
//! zenohd router.

//!
//! ## The C++ twin (phase-462 W1)
//!
//! `contract-monitor-cpp` is `contract-monitor-pub` written against the C
//! ABI a generated C++ entry uses: the same row installed through
//! `nros_cpp_install_monitors`, the stock `Publisher<Header>` whose facade
//! bumps the row's cell, `nros_cpp_executor_drain_violations` for the drain.
//! Its two cases are the W1 "done-when": the violating twin reports
//! `rate-hierarchy-runtime` from the same row the Rust twin declares, and the
//! `CM_CONTRACT=0` twin installs zero rows and stays silent -- RFC-0052's
//! claim that an uncontracted image carries no monitor.

use std::{path::PathBuf, process::Command, time::Duration};

use nros_tests::{
    TestResult,
    fixtures::{
        ManagedProcess, RequireFixture, Rmw, ZenohRouter, build_cmake_leaf_rmw,
        build_contract_monitor_diagsink, build_contract_monitor_pub, build_contract_monitor_route,
        build_contract_monitor_sub, build_monitor_capacity, require_zenohd, zenohd_unique,
    },
    output::{
        CONTRACT_MONITOR_DIAG_PREFIX, CONTRACT_MONITOR_DIAGSINK_READY_MARKER,
        RULE_LATE_TAKE_RUNTIME, RULE_RATE_HIERARCHY_RUNTIME,
    },
};
use rstest::rstest;

/// Spawn one contract-monitor bin wired to the shared router.
fn spawn(
    bin: &std::path::Path,
    name: &str,
    locator: &str,
    envs: &[(&str, &str)],
) -> ManagedProcess {
    let mut cmd = Command::new(bin);
    cmd.env("RUST_LOG", "info")
        .env("NROS_LOCATOR", locator)
        .env("NROS_SESSION_MODE", "client");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    ManagedProcess::spawn_image(cmd, name.to_string()).expect("spawn contract-monitor bin")
}

/// Violating pair: the slow + stale publisher trips the rate contract and the
/// sub's latency contract; both rules land on `/diagnostics`.
#[rstest]
fn contract_monitor_violations_report_on_diagnostics(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let pub_bin = build_contract_monitor_pub().require("contract-monitor-pub");
    let sub_bin = build_contract_monitor_sub().require("contract-monitor-sub");
    let diagsink_bin = build_contract_monitor_diagsink().require("contract-monitor-diagsink");
    let locator = zenohd_unique.locator();

    // Observer first, so its /diagnostics subscription is live before either
    // monitor publishes. Long window so it outlives the ~13 s rate warm-up.
    let mut diagsink = spawn(
        diagsink_bin,
        "cm-diagsink",
        &locator,
        &[("CM_RUN_MS", "32000")],
    );
    diagsink
        .wait_for_output_pattern(
            CONTRACT_MONITOR_DIAGSINK_READY_MARKER,
            Duration::from_secs(8),
        )
        .expect("diagsink did not become ready");

    let mut sub = spawn(sub_bin, "cm-sub", &locator, &[("CM_RUN_MS", "30000")]);
    sub.wait_for_output_pattern("subscribed", Duration::from_secs(8))
        .expect("sub did not become ready");

    // Slow (2 Hz < 10 Hz declared) + stale (2 s > 200 ms declared).
    let mut publisher = spawn(
        pub_bin,
        "cm-pub",
        &locator,
        &[
            ("CM_RUN_MS", "28000"),
            ("CM_PERIOD_MS", "500"),
            ("CM_STALE_MS", "2000"),
        ],
    );

    // Age fires as soon as a stale message is taken (fast); rate needs two
    // ~5 s windows to measure, so give it a generous ceiling.
    // The timeout error carries what the diagsink actually printed, and that is
    // the whole diagnostic — `unwrap_or_default()` used to drop it, leaving an
    // empty `got:` that cannot distinguish "the rule never fired" from "the
    // observer printed nothing at all".
    //
    // But it must NOT flow into the string the assertions search: the error
    // text NAMES the pattern it was waiting for (`did not print
    // `late-take-runtime``), so folding it into `seen` makes
    // `seen.contains(RULE_LATE_TAKE_RUNTIME)` match the complaint about the
    // missing rule and the test passes exactly when it should fail. Evidence
    // goes in the panic MESSAGE; only real output goes in `seen`.
    // issue 0670 — `collect_until_count` is this closure, promoted to
    // `nros_tests::process` so the next test needing it does not re-derive the
    // separation (and does not re-derive it WRONG: both obvious spellings,
    // `unwrap_or_default()` and `unwrap_or_else(|e| e.to_string())`, are the
    // traps described above).
    let mut why = String::new();
    let mut wait_rule = |proc: &mut ManagedProcess, rule: &str, secs: u64| -> String {
        let (out, diag) = proc.collect_until_count(rule, 1, Duration::from_secs(secs));
        if let Some(d) = diag {
            why.push_str(&d);
        }
        out
    };
    let age_out = wait_rule(&mut diagsink, RULE_LATE_TAKE_RUNTIME, 14);
    let rate_out = wait_rule(&mut diagsink, RULE_RATE_HIERARCHY_RUNTIME, 18);

    publisher.kill();
    sub.kill();
    diagsink.kill();

    let seen = format!("{age_out}{rate_out}");
    assert!(
        seen.contains(RULE_LATE_TAKE_RUNTIME),
        "expected late-take-runtime on /diagnostics (stale stamp), got:\n{seen}{why}"
    );
    assert!(
        seen.contains(RULE_RATE_HIERARCHY_RUNTIME),
        "expected rate-hierarchy-runtime on /diagnostics (slow publish), got:\n{seen}{why}"
    );
}

/// Compliant twin: a fast (20 Hz) publisher with fresh stamps meets both
/// contracts, so `/diagnostics` carries neither contract's rule while
/// messages still flow. Host-scheduling rules are not judged (issue 3127).
#[rstest]
fn contract_monitor_compliant_pair_stays_silent(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let pub_bin = build_contract_monitor_pub().require("contract-monitor-pub");
    let sub_bin = build_contract_monitor_sub().require("contract-monitor-sub");
    let diagsink_bin = build_contract_monitor_diagsink().require("contract-monitor-diagsink");
    let locator = zenohd_unique.locator();

    let mut diagsink = spawn(
        diagsink_bin,
        "cm-diagsink-ok",
        &locator,
        &[("CM_RUN_MS", "18000")],
    );
    diagsink
        .wait_for_output_pattern(
            CONTRACT_MONITOR_DIAGSINK_READY_MARKER,
            Duration::from_secs(8),
        )
        .expect("diagsink did not become ready");

    let mut sub = spawn(sub_bin, "cm-sub-ok", &locator, &[("CM_RUN_MS", "16000")]);
    sub.wait_for_output_pattern("subscribed", Duration::from_secs(8))
        .expect("sub did not become ready");

    // Fast (20 Hz) + fresh (0 ms stale) meets min_rate_hz AND max_latency_ms.
    let mut publisher = spawn(
        pub_bin,
        "cm-pub-ok",
        &locator,
        &[
            ("CM_RUN_MS", "14000"),
            ("CM_PERIOD_MS", "50"),
            ("CM_STALE_MS", "0"),
        ],
    );

    // Confirm the graph is alive (the sub is receiving) so silence means
    // "no violation", not "no traffic".
    sub.wait_for_output_count("received header", 5, Duration::from_secs(10))
        .expect("compliant sub received no messages — graph not alive");

    // Drain the observer across two rate windows (~12 s), the WHOLE window:
    // `collect_until` returns at the first DIAG line, so one call would stop
    // at an unrelated rule and never see a contract violation printed after it.
    let window = Duration::from_secs(12);
    let start = std::time::Instant::now();
    let mut diag_out = String::new();
    loop {
        let left = window.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        diag_out.push_str(&diagsink.collect_until(CONTRACT_MONITOR_DIAG_PREFIX, left));
    }

    publisher.kill();
    sub.kill();
    diagsink.kill();

    // Issue 3127: judge the two contracts this pair declares and meets.
    // `release-jitter-runtime` and the other executor rules measure how the
    // HOST scheduled the spin loop, which a loaded runner can starve for a
    // period; such a line stays in the printed output, unjudged.
    for rule in [RULE_LATE_TAKE_RUNTIME, RULE_RATE_HIERARCHY_RUNTIME] {
        assert!(
            !diag_out.contains(rule),
            "compliant pair must not report {rule} on /diagnostics, got:\n{diag_out}"
        );
    }
    if diag_out.contains(CONTRACT_MONITOR_DIAG_PREFIX) {
        eprintln!("other rules seen on /diagnostics (not judged here, issue 3127):\n{diag_out}");
    }
}

/// phase-462 W1 -- the C++ twin, a one-package C++ workspace whose `main()`
/// is the image's owned entry (`examples/fixtures.toml` row
/// `contract-monitor-cpp`, prebuilt by the linux/cpp/zenoh fixture lane).
fn build_contract_monitor_cpp() -> TestResult<PathBuf> {
    build_cmake_leaf_rmw(
        "packages/testing/nros-tests/bins/contract-monitor-cpp",
        "contract_monitor_cpp",
        Rmw::Zenoh,
    )
}

/// The row the Rust twin declares by hand (`pub.rs`'s `MONITORS`), as the
/// C++ twin prints the row it installed. Field for field: same topic, same
/// endpoint ref, same declared minimum, no latency contract.
const CPP_TWIN_ROW: &str = "cm_pub_cpp: row topic=/cm_header fqn=/cm/pub/cm_header min_rate_hz_milli=10000 max_latency_ms=0";

/// C++ twin, violating: one row installed through the C ABI, a publisher
/// held at 2 Hz under a 10 Hz contract, `rate-hierarchy-runtime` on the
/// drain within one check window -- the same rule, from the same row, the
/// Rust twin reports.
#[rstest]
fn contract_monitor_cpp_twin_reports_rate_violation(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let bin = build_contract_monitor_cpp().require("contract-monitor-cpp");
    let locator = zenohd_unique.locator();

    let mut publisher = spawn(
        &bin,
        "cm-pub-cpp",
        &locator,
        &[
            ("CM_RUN_MS", "28000"),
            ("CM_PERIOD_MS", "500"),
            ("CM_CONTRACT", "1"),
        ],
    );
    // One wait, for the row line: it is printed right after the install
    // line, from the same install, so seeing it is seeing both. (Two waits
    // in a row lose the second line when both arrive in one read.)
    publisher
        .wait_for_output_pattern(CPP_TWIN_ROW, Duration::from_secs(8))
        .expect("C++ twin did not install the Rust twin's row");

    // Rate needs two ~5 s windows to measure (open, then roll); same ceiling
    // as the Rust twin's case. Evidence goes in the panic message, never in
    // the string the assertion searches (see the Rust case for why).
    let (out, why) =
        publisher.collect_until_count(RULE_RATE_HIERARCHY_RUNTIME, 1, Duration::from_secs(18));
    publisher.kill();
    assert!(
        out.contains(RULE_RATE_HIERARCHY_RUNTIME),
        "expected rate-hierarchy-runtime on the C++ twin's drain (2 Hz < 10 Hz declared), got:\n{out}{}",
        why.unwrap_or_default()
    );
    // `log_violation` prints `contract violation: <rule> <fqn> measured=…
    // declared=…` — the fqn bare, after the rule. This asserted `fqn=<fqn>`,
    // a spelling the violation line has never had (only the twin's own ROW
    // line uses `fqn=`), so it could not pass; no lane ran it until host-tests
    // reached `test-all` again (issue 1651).
    let named = format!("{RULE_RATE_HIERARCHY_RUNTIME} /cm/pub/cm_header measured=");
    assert!(
        out.contains(&named),
        "the violation must name the installed row's fqn (`{named}`), got:\n{out}"
    );
}

/// C++ twin, uncontracted (`CM_CONTRACT=0`): the same binary, the same slow
/// publisher, zero rows installed -- and nothing on the drain, because there
/// is no row to check. This is RFC-0052's zero-cost claim at the row level.
#[rstest]
fn contract_monitor_cpp_uncontracted_twin_carries_zero_rows(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let bin = build_contract_monitor_cpp().require("contract-monitor-cpp");
    let locator = zenohd_unique.locator();

    let mut publisher = spawn(
        &bin,
        "cm-pub-cpp-uncontracted",
        &locator,
        &[
            ("CM_RUN_MS", "16000"),
            ("CM_PERIOD_MS", "500"),
            ("CM_CONTRACT", "0"),
        ],
    );
    publisher
        .wait_for_output_pattern(
            "cm_pub_cpp: installed 0 monitor rows",
            Duration::from_secs(8),
        )
        .expect("uncontracted C++ twin did not report its (empty) install");
    // Confirm it is publishing (so silence means "no row", not "no traffic"),
    // then drain across two rate windows: no rule may appear.
    publisher
        .wait_for_output_pattern("cm_pub_cpp: published 4 headers", Duration::from_secs(6))
        .expect("uncontracted C++ twin published nothing");
    let out = publisher.collect_until(CONTRACT_MONITOR_DIAG_PREFIX, Duration::from_secs(12));
    publisher.kill();
    assert!(
        !out.contains(CONTRACT_MONITOR_DIAG_PREFIX),
        "an uncontracted C++ image must report no contract violation, got:\n{out}"
    );
    assert!(
        !out.contains("cm_pub_cpp: row "),
        "an uncontracted C++ image must install no row, got:\n{out}"
    );
}

/// Run the capacity fixture with `MC_ROWS=<rows>` to completion and return
/// what it printed. `examples/fixtures.toml` row `monitor-capacity`, built with
/// `NROS_EXECUTOR_MAX_MONITORS=14` stated.
fn run_monitor_capacity(locator: &str, rows: &str) -> String {
    let bin = build_monitor_capacity().require("monitor-capacity");
    let mut p = spawn(bin, &format!("mc-{rows}"), locator, &[("MC_ROWS", rows)]);
    p.wait_for_all_output(Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("monitor-capacity (MC_ROWS={rows}) did not finish: {e}"))
}

/// phase-496 W1 (issue 1471) -- the Autoware Safety Island's shape: 14
/// contracted rate rows on ONE executor install, where `MAX_MONITORS = 8`
/// refused them (the C++ setup returned -6 before any node existed).
#[rstest]
fn fourteen_monitor_rows_install_on_one_executor(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let out = run_monitor_capacity(&zenohd_unique.locator(), "14");
    assert!(
        out.contains("mc: installed 14 monitor rows (cap 14)"),
        "14 rows against NROS_EXECUTOR_MAX_MONITORS=14 must install, got:\n{out}"
    );
}

/// ... and a 15th against the same stated 14 is REFUSED, never truncated, with
/// the knob to raise named in the runtime's own words.
#[rstest]
fn a_fifteenth_monitor_row_is_refused_naming_the_knob(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let out = run_monitor_capacity(&zenohd_unique.locator(), "15");
    assert!(
        out.contains("mc: install refused: monitor table has 15 rows but this executor watches 14"),
        "15 rows against NROS_EXECUTOR_MAX_MONITORS=14 must be refused, got:\n{out}"
    );
    assert!(
        out.contains("raise NROS_EXECUTOR_MAX_MONITORS"),
        "the refusal must name the knob to raise, got:\n{out}"
    );
    assert!(
        !out.contains("mc: installed"),
        "a refused table must not be reported installed:\n{out}"
    );
}

/// phase-503 -- a supervised route whose output never comes calls the
/// reaction hook, over a real zenoh graph.
///
/// `contract-monitor-pub` feeds the route's trigger (`/cm_header`) at 20 Hz;
/// `contract-monitor-route` takes it and owns the route's output, which it
/// never publishes. Its row supervises the route with a 150 ms deadline and
/// reaction id 7 (mechanism timer), so every take misses: the hook prints
/// `CM_REACTION id=7 row=0 rule=11 ... declared_ms=150 mechanism=1`, and the
/// verdict `route-deadline-runtime` is drained once (report once until a
/// route is within budget, which none is here). Before phase-503 the route
/// stayed pending and nothing at all was reported.
#[rstest]
fn supervised_route_with_no_output_calls_the_reaction_hook(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let pub_bin = build_contract_monitor_pub().require("contract-monitor-pub");
    let route_bin = build_contract_monitor_route().require("contract-monitor-route");
    let locator = zenohd_unique.locator();

    let mut route = spawn(
        route_bin,
        "cm-route",
        &locator,
        &[("CM_RUN_MS", "12000"), ("CM_ROUTE_DEADLINE_MS", "150")],
    );
    route
        .wait_for_output_pattern("subscribed", Duration::from_secs(8))
        .expect("route handler did not become ready");
    let mut publisher = spawn(
        pub_bin,
        "cm-pub-route",
        &locator,
        &[
            ("CM_RUN_MS", "10000"),
            ("CM_PERIOD_MS", "50"),
            ("CM_STALE_MS", "0"),
        ],
    );

    let (out, why) = route.collect_until_count("CM_REACTION", 3, Duration::from_secs(10));
    publisher.kill();
    route.kill();
    let why = why.unwrap_or_default();

    let reactions: Vec<&str> = out.lines().filter(|l| l.contains("CM_REACTION")).collect();
    assert!(
        reactions.len() >= 3,
        "expected the hook on every missed take, got:\n{out}{why}"
    );
    for line in &reactions {
        assert!(
            line.contains("id=7 row=0 rule=11 ") && line.contains("declared_ms=150 mechanism=1"),
            "reaction carries the row's id, index, rule and mechanism: {line}"
        );
    }
    let verdicts = out
        .lines()
        .filter(|l| l.contains("CM_VIOLATION route-deadline-runtime /cm/route/out"))
        .count();
    assert_eq!(
        verdicts, 1,
        "the verdict is recorded once until recovery, got:\n{out}"
    );
}

/// phase-503 -- a supervised route under `mechanism: executor` answered late
/// by ONE long callback: the trigger's callback sleeps 300 ms and then
/// publishes the output. The trigger comes every 500 ms, so each dispatch
/// takes one sample (a faster feed keeps the subscription's queue non-empty
/// and one dispatch drains it for seconds). The executor's overdue check cannot run while the
/// callback holds the spin thread, and the route is answered by the time it
/// could, so the miss is caught at completion: every reaction carries the
/// completion's measured time (>= 300 ms, not the ~150 ms an overdue check
/// would report), mechanism 0, and `route-deadline-runtime` is drained once
/// beside `route-latency-runtime`.
#[rstest]
fn supervised_route_answered_late_by_one_callback_calls_the_reaction_hook(
    zenohd_unique: ZenohRouter,
) {
    require_zenohd();
    let pub_bin = build_contract_monitor_pub().require("contract-monitor-pub");
    let route_bin = build_contract_monitor_route().require("contract-monitor-route");
    let locator = zenohd_unique.locator();

    let mut route = spawn(
        route_bin,
        "cm-route-late",
        &locator,
        &[
            ("CM_RUN_MS", "12000"),
            ("CM_ROUTE_DEADLINE_MS", "150"),
            ("CM_ROUTE_LATE_MS", "300"),
            ("CM_MECHANISM", "0"),
        ],
    );
    route
        .wait_for_output_pattern("subscribed", Duration::from_secs(8))
        .expect("route handler did not become ready");
    let mut publisher = spawn(
        pub_bin,
        "cm-pub-route-late",
        &locator,
        &[
            ("CM_RUN_MS", "10000"),
            ("CM_PERIOD_MS", "500"),
            ("CM_STALE_MS", "0"),
        ],
    );

    let (out, why) = route.collect_until_count("CM_REACTION", 3, Duration::from_secs(10));
    publisher.kill();
    route.kill();
    let why = why.unwrap_or_default();

    let reactions: Vec<&str> = out.lines().filter(|l| l.contains("CM_REACTION")).collect();
    assert!(
        reactions.len() >= 3,
        "expected the hook on every late take, got:\n{out}{why}"
    );
    for line in &reactions {
        assert!(
            line.contains("id=7 row=0 rule=11 ") && line.contains("declared_ms=150 mechanism=0"),
            "reaction carries the row's id, index, rule and mechanism: {line}"
        );
        let measured: u32 = line
            .split_whitespace()
            .find_map(|f| f.strip_prefix("measured_ms="))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("no measured_ms in {line}"));
        assert!(
            measured >= 300,
            "caught at completion, after the callback's 300 ms: {line}"
        );
    }
    let count = |rule: &str| {
        out.lines()
            .filter(|l| l.contains(&format!("CM_VIOLATION {rule} /cm/route/out")))
            .count()
    };
    assert_eq!(
        count("route-deadline-runtime"),
        1,
        "the deadline verdict is recorded once until recovery, got:\n{out}"
    );
    assert_eq!(
        count("route-latency-runtime"),
        1,
        "the completion verdict stays, got:\n{out}"
    );
}

/// The unsupervised twin: the same route with no deadline (0) is judged only
/// on completion, which never comes, so no reaction and no deadline verdict.
#[rstest]
fn unsupervised_route_with_no_output_stays_silent(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let pub_bin = build_contract_monitor_pub().require("contract-monitor-pub");
    let route_bin = build_contract_monitor_route().require("contract-monitor-route");
    let locator = zenohd_unique.locator();

    let mut route = spawn(
        route_bin,
        "cm-route-off",
        &locator,
        &[("CM_RUN_MS", "6000"), ("CM_ROUTE_DEADLINE_MS", "0")],
    );
    route
        .wait_for_output_pattern("subscribed", Duration::from_secs(8))
        .expect("route handler did not become ready");
    let mut publisher = spawn(
        pub_bin,
        "cm-pub-route-off",
        &locator,
        &[
            ("CM_RUN_MS", "5000"),
            ("CM_PERIOD_MS", "50"),
            ("CM_STALE_MS", "0"),
        ],
    );
    let (out, _) = route.collect_until_count("cm_route: done", 1, Duration::from_secs(10));
    publisher.kill();
    route.kill();
    assert!(!out.contains("CM_REACTION"), "{out}");
    assert!(!out.contains("route-deadline-runtime"), "{out}");
}
