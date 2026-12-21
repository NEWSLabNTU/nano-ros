//! The C++ publisher's upstream-shaped accessors, answered by a live zenoh
//! backend rather than the stub RMW the compile-time call-site probes link.
//!
//! **Bucket: matrix consumer.** The cell `(Linux, Cpp, Zenoh,
//! AdvertisedState, Workspace)` of `matrix::CELLS`.
//!
//! A router and two processes. The probe (`bins/publisher-graph-gid-probe-cpp`)
//! creates two `std_msgs/Int32` publishers, on a topic the int32 sink will
//! subscribe to and on one nothing subscribes to, and reports:
//!
//! - the zero-argument `get_subscription_count()` of each, read from the graph
//!   of the node's executor. It must move from 0 to 1 on the subscribed
//!   publisher once the sink is up, stay 0 on the other, and never take the
//!   fallback (answer 1 and log once) that a graph error would take;
//! - `const rmw_gid_t& get_gid()` beside the buffer form
//!   `get_gid(uint8_t (&)[24])`. The two gids must be distinct and nonzero,
//!   carry a null `implementation_identifier` (a backend gid; a locally minted
//!   one is marked `"nros_local"`), and equal the buffer form byte for byte.
//!
//! The control: the same probe, run with `PG_CONTROL=1`, reads the count of a
//! publisher that was never created. It must answer 1 and print the fallback
//! log line, which shows that line reaches the output the main case checks for
//! its absence.
//!
//! ## Prerequisites
//!
//! - the rows `publisher-graph-gid-probe-cpp` and `int32-sink-zenoh`
//!   (`just build-test-fixtures lane=linux`)
//! - `rmw_zenohd` (the router)
//!
//! Run with: `cargo nextest run -p nros-tests --test cpp_publisher_graph_gid_e2e`

use std::{path::PathBuf, process::Command, time::Duration};

use nros_tests::{
    TestResult,
    fixtures::{
        ManagedProcess, RequireFixture, Rmw, ZenohRouter, build_cmake_leaf_rmw, require_zenohd,
        spawn_int32_sink, zenohd_unique,
    },
    matrix::{self, Consumer, Kind, Lang, PlatformId, Rmw as MatrixRmw, Workload},
    output::{
        PUB_GRAPH_GID_CONTROL, PUB_GRAPH_GID_COUNT, PUB_GRAPH_GID_LINE, PUB_GRAPH_GID_READY,
        SUBSCRIPTION_COUNT_FALLBACK_LOG,
    },
};
use rstest::rstest;

/// The topic the sink subscribes to; the probe's other publisher is on
/// `/pg_unlistened`, which nothing subscribes to.
const LISTENED_TOPIC: &str = "/pg_listened";

/// The buffer form's width, `Publisher<M>::GID_SIZE`, in hex digits.
const GID_HEX_LEN: usize = 48;

fn build_probe() -> TestResult<PathBuf> {
    build_cmake_leaf_rmw(
        "packages/testing/nros-tests/bins/publisher-graph-gid-probe-cpp",
        "publisher_graph_gid_probe_cpp",
        Rmw::Zenoh,
    )
}

fn spawn_probe(
    bin: &std::path::Path,
    label: &str,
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
    ManagedProcess::spawn_image(cmd, label).unwrap_or_else(|e| panic!("spawn {label}: {e}"))
}

/// One publisher's gid line.
#[derive(Debug)]
struct GidLine {
    upstream: String,
    identifier: String,
    buffer: String,
    buffer_rc: i32,
}

/// The value of `key=` in a space-separated `key=value` line.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace()
        .find_map(|tok| tok.strip_prefix(key)?.strip_prefix('='))
}

/// The gid line for publisher `name`, from the probe's output.
fn gid_line(out: &str, name: &str) -> GidLine {
    let line = out
        .lines()
        .filter_map(|l| l.split_once(PUB_GRAPH_GID_LINE).map(|(_, rest)| rest))
        .find(|rest| field(rest, "pub") == Some(name))
        .unwrap_or_else(|| panic!("no gid line for publisher `{name}` in:\n{out}"));
    let get = |key: &str| {
        field(line, key)
            .unwrap_or_else(|| panic!("gid line `{line}` has no `{key}=`"))
            .to_string()
    };
    GidLine {
        upstream: get("upstream"),
        identifier: get("identifier"),
        buffer: get("buffer"),
        buffer_rc: get("buffer_rc")
            .parse()
            .unwrap_or_else(|e| panic!("gid line `{line}`: buffer_rc: {e}")),
    }
}

fn count_line(listened: usize, unlistened: usize) -> String {
    format!("{PUB_GRAPH_GID_COUNT}listened={listened} unlistened={unlistened}")
}

/// The probe's two publishers: the zero-argument subscription count reads the
/// real graph (1 on the subscribed publisher, 0 on the other, no fallback),
/// and both gid forms carry the same distinct, nonzero backend gid.
#[rstest]
fn cpp_publisher_count_and_gid_answer_from_live_zenoh(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let bin = build_probe().require("publisher-graph-gid-probe-cpp");
    let locator = zenohd_unique.locator();

    let mut probe = spawn_probe(
        &bin,
        "pub-graph-gid-probe-cpp",
        &locator,
        &[("PG_RUN_MS", "60000")],
    );
    let mut out = probe
        .wait_for_output_pattern(PUB_GRAPH_GID_READY, Duration::from_secs(15))
        .unwrap_or_else(|e| panic!("probe never created its publishers: {e}"));

    // The gids, both forms.
    let a = gid_line(&out, "listened");
    let b = gid_line(&out, "unlistened");
    for (name, g) in [("listened", &a), ("unlistened", &b)] {
        assert_eq!(
            g.buffer_rc, 0,
            "{name}: the buffer form get_gid(buf) failed: {g:?}"
        );
        assert_eq!(
            g.identifier, "null",
            "{name}: get_gid() must be the backend's gid (null implementation_identifier), \
             not a locally minted one: {g:?}"
        );
        assert_eq!(g.upstream.len(), GID_HEX_LEN, "{name}: {g:?}");
        assert!(
            g.upstream.chars().any(|c| c != '0'),
            "{name}: get_gid() is all-zero: {g:?}"
        );
        assert_eq!(
            g.upstream, g.buffer,
            "{name}: get_gid() and get_gid(buf) disagree: {g:?}"
        );
    }
    assert_ne!(
        a.upstream, b.upstream,
        "the two publishers share a gid: {a:?} / {b:?}"
    );

    // Nobody subscribes yet: the first reading is 0 on both.
    out += &probe
        .wait_for_output_pattern(PUB_GRAPH_GID_COUNT, Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("probe printed no subscription count: {e}"));
    let first = out
        .lines()
        .find(|l| l.contains(PUB_GRAPH_GID_COUNT))
        .expect("the count line just waited for");
    assert!(
        first.contains(&count_line(0, 0)),
        "with no subscriber on the router the first reading must be 0 and 0, got `{first}`"
    );

    // A second process subscribes to ONE of the two topics.
    let mut sink = spawn_int32_sink(Some(LISTENED_TOPIC), &locator);
    let want = count_line(1, 0);
    match probe.wait_for_output_pattern(&want, Duration::from_secs(20)) {
        Ok(more) => out += &more,
        Err(e) => {
            sink.kill();
            probe.kill();
            panic!("the subscribed publisher's count never read 1 with the other at 0: {e}");
        }
    }
    // A little longer, so a later reading or a late fallback line is seen too.
    out += &probe.collect_until(PUB_GRAPH_GID_CONTROL, Duration::from_secs(3));
    sink.kill();
    probe.kill();

    let last = out
        .lines()
        .rfind(|l| l.contains(PUB_GRAPH_GID_COUNT))
        .expect("count lines were seen");
    assert!(
        last.contains(&want),
        "the count must stay 1 and 0 while the sink is up, last reading `{last}`; output:\n{out}"
    );
    assert!(
        !out.contains(SUBSCRIPTION_COUNT_FALLBACK_LOG),
        "get_subscription_count() took its fallback (graph unreadable), so its 1 is not \
         the graph's; output:\n{out}"
    );
}

/// The control: on a publisher that was never created, the zero-argument count
/// answers 1 and the fallback line appears in the probe's output, so the main
/// case's check for that line's absence can fail.
#[rstest]
fn cpp_publisher_count_fallback_logs_once_where_the_main_case_reads(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let bin = build_probe().require("publisher-graph-gid-probe-cpp");
    let locator = zenohd_unique.locator();

    let mut probe = spawn_probe(
        &bin,
        "pub-graph-gid-probe-cpp-control",
        &locator,
        &[("PG_CONTROL", "1")],
    );
    let out = probe
        .wait_for_all_output(Duration::from_secs(15))
        .unwrap_or_else(|e| panic!("control run printed nothing: {e}"));
    probe.kill();

    let control = format!("{PUB_GRAPH_GID_CONTROL}count=1");
    assert!(
        out.contains(&control),
        "the never-created publisher must answer 1 (`{control}`); output:\n{out}"
    );
    assert_eq!(
        nros_tests::count_pattern(&out, SUBSCRIPTION_COUNT_FALLBACK_LOG),
        1,
        "the fallback must log exactly once; output:\n{out}"
    );
}

/// The cases above are exactly the Runtime cells assigned to this binary.
#[test]
fn cases_match_their_matrix_cells() {
    matrix::assert_consumer_cases(
        Consumer::CppPublisherGraphGid,
        &[(
            PlatformId::Linux,
            Lang::Cpp,
            MatrixRmw::Zenoh,
            Workload::AdvertisedState,
            Kind::Workspace,
        )],
    );
}
