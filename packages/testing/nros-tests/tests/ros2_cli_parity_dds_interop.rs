//! The phase-556 `ros2` CLI parity queries (W2 to W6) on the two DDS
//! backends: Cyclone DDS (W16) and XRCE-DDS (W17).
//!
//! `ros2_cli_parity_interop` asks them on zenoh. Every answer comes from code
//! of the backend's own, which no zenoh cell exercises (phase-556 W9): on
//! Cyclone, `ros_discovery_info` from `graph.cpp`, the DDS topic names from
//! `topic_prefix.hpp` and the QoS the endpoints announce through SEDP; on
//! XRCE, `ros_discovery_info` from `graph.c` and the entities the Agent
//! creates for the client. So the same questions are asked here, of the same
//! stock peers.
//!
//! Each side runs alone on a ROS domain of its own (`nros_tests::ros2_compat`,
//! [`Backend`]). The Cyclone pair's stock peer and CLI run
//! `rmw_cyclonedds_cpp`; the XRCE pair's run `rmw_fastrtps_cpp`, the vendor of
//! the Agent, which the nano-ros side's image dials alone. Both halves of
//! every pair are pinned to loopback.
//!
//! Every case runs once per backend, as an rstest case named for it
//! (`::case_1_cyclonedds`, `::case_2_xrce`); `interop::CASE_CELLS` maps each
//! to its cell, `native-ros2-cli-parity-graph-rust-{cyclonedds,xrce}`.
//!
//! The pairs (nano-ros fixture : stock peer) are the zenoh file's, built for
//! the backend:
//!
//! | query | nano-ros | stock |
//! |---|---|---|
//! | params | `param-two-node-talker` (`/alpha`, `/beta`) | `fixtures/ros2-param-peer/param_peer.py` (rclpy) |
//! | params, refusal reasons | `param-two-node-talker` (`/alpha`) | `turtlesim turtlesim_node` (rclcpp) |
//! | service | rust workspace `linux_service_server` / `linux_service_client` | `demo_nodes_cpp add_two_ints_server` / `_client` |
//! | action | rust workspace `linux_action_server` / `linux_action_client` | `examples_rclcpp_minimal_action_server` / `_client` |
//! | pubsub | `examples/linux/rust/talker`, rust workspace `linux_listener` | `demo_nodes_cpp talker` / `listener` |
//!
//! What the zenoh file covers and this one does not: the C and C++ parameter
//! examples and the read-only refusal (whose nano-ros side is the C example),
//! and the endpoint with every QoS policy off its default (whose fixture,
//! `qos-override-pubsub`, is built for zenoh only).
//!
//! The answers are compared exactly as on zenoh: each side's own node name
//! becomes `<node>`, and nothing else is normalised unless a call site says
//! so. A difference that is not by design is a gap, held by an expected-failure
//! test naming its issue in a source comment, as on zenoh.
//!
//! Live peer: the host's ROS 2 (Humble) with `rmw_cyclonedds_cpp` and
//! `rmw_fastrtps_cpp`, and a Micro XRCE-DDS Agent built against it (`just
//! setup xrce`). Nothing compiles at run time.

use nros_tests::{
    fixtures::{
        RequireFixture, Rmw, build_native_param_two_node_talker_cyclonedds,
        build_native_param_two_node_talker_xrce, build_native_talker_rmw, linux_pair_image,
    },
    ros2::{DEFAULT_ROS_DISTRO, is_ros2_package_available},
    ros2_compat::{
        Backend, CliAnswer, Compared, GraphSide, Implementation, NODE_PLACEHOLDER,
        PARAMETER_SERVICES, Pair, changed_lines, compare, is_parameter_service_line,
        only_lines_containing, parameter_service_lines, without_lines_containing,
    },
};
use rstest::rstest;
use std::{path::PathBuf, time::Duration};

/// DDS discovery and the Agent's entity creation take longer than a zenoh
/// router's, so each readiness wait is longer than the zenoh file's 20 s.
const SETTLE: Duration = Duration::from_secs(40);

/// A stock package the peer needs. Missing is an unmet precondition of the
/// host, named with its apt package.
fn require_stock_package(pkg: &str) {
    if !is_ros2_package_available(DEFAULT_ROS_DISTRO, pkg) {
        nros_tests::unmet!(
            "the stock ROS 2 package `{pkg}` is not installed (apt: \
             `ros-{DEFAULT_ROS_DISTRO}-{}`); the compatibility tests compare a nano-ros \
             node against it",
            pkg.replace('_', "-")
        );
    }
}

/// Holds a measured difference between nano-ros and stock in expected-failure
/// form. `gap_present` recognises the recorded difference.
///
/// * the answers agree: the gap is fixed, and the test must be flipped to the
///   plain check, so this FAILS saying so;
/// * the recorded difference is there: passes;
/// * they differ some other way: FAILS, because the test no longer measures
///   what it records.
fn hold_gap(c: &Compared, what: &str, gap_present: impl Fn(&[String]) -> bool) {
    let Some(diff) = c.diff() else {
        panic!(
            "{what}: nano-ros now answers `ros2 {}` exactly as stock ROS 2 does. This test \
             held that difference as a known gap so that a fix would be noticed. Change it to \
             the plain compatibility check (`Compared::assert_same`), and close the gap it \
             tracked.\n\n{}",
            c.query,
            c.report()
        );
    };
    if !gap_present(&changed_lines(&diff)) {
        panic!(
            "{what}: nano-ros and stock ROS 2 still answer `ros2 {}` differently, but not in \
             the way this test records (- nano-ros only, + stock only):\n{diff}\n\nIf nano-ros \
             changed this answer on purpose to match stock, change this test to the plain \
             compatibility check (`Compared::assert_same`). Otherwise the answer moved and \
             the recorded difference needs measuring again.\n\n{}",
            c.query,
            c.report()
        );
    }
}

/// The default node interfaces a stock node lists and a Cyclone DDS image
/// built through the workspace-entry road does not create, as `ros2 node info`
/// (`indent` 4) and `ros2 service list -t` (`indent` 0) print them for a node
/// whose name is normalised to `<node>`.
// #5410: the `rcl_interfaces` type descriptors fail to register in
// those images, so their parameter services, `/rosout` and
// `/parameter_events` are never created.
fn cyclone_missing_parameter_service_lines(node_info: bool) -> Vec<String> {
    PARAMETER_SERVICES
        .iter()
        .map(|(s, ty)| {
            if node_info {
                format!("+     {NODE_PLACEHOLDER}/{s}: {ty}")
            } else {
                format!("+ {NODE_PLACEHOLDER}/{s} [{ty}]")
            }
        })
        .collect()
}

fn has_line(a: &CliAnswer, needle: &str) -> bool {
    a.output.lines().any(|l| l.contains(needle))
}

/// The two-node parameter image built for `backend`.
fn param_image(backend: Backend) -> PathBuf {
    match backend {
        Backend::CycloneDds => build_native_param_two_node_talker_cyclonedds()
            .require("param-two-node-talker-cyclone")
            .to_path_buf(),
        Backend::Xrce => build_native_param_two_node_talker_xrce()
            .require("param-two-node-talker-xrce")
            .to_path_buf(),
        Backend::Zenoh => unreachable!("the zenoh queries live in ros2_cli_parity_interop"),
    }
}

/// The talker example built for `backend`.
fn talker_image(backend: Backend) -> PathBuf {
    let image = match backend {
        Backend::CycloneDds => build_native_talker_rmw(Rmw::Cyclonedds),
        Backend::Xrce => build_native_talker_rmw(Rmw::Xrce),
        Backend::Zenoh => unreachable!("the zenoh queries live in ros2_cli_parity_interop"),
    };
    image
        .require(&format!("native-rust-talker ({backend})"))
        .to_path_buf()
}

/// A rust workspace image (`listener`, `service-server`, …) built for
/// `backend`: `cyclonedds` or `xrce` resolves it.
///
/// Each call site spells both resolutions in full, role and RMW literal: the
/// live-peer lane derives the fixture rows a cell builds from these calls,
/// and reads any variable argument as "every value", which builds rows no
/// case here uses.
fn workspace_image(
    role: &str,
    backend: Backend,
    cyclonedds: fn() -> nros_tests::TestResult<PathBuf>,
    xrce: fn() -> nros_tests::TestResult<PathBuf>,
) -> PathBuf {
    let image = match backend {
        Backend::CycloneDds => cyclonedds(),
        Backend::Xrce => xrce(),
        Backend::Zenoh => unreachable!("the zenoh queries live in ros2_cli_parity_interop"),
    };
    image.require(&format!("rust workspace {role} ({backend})"))
}

/// A nano-ros image and a stock node, each alone on a graph of its own.
fn role_pair(
    backend: Backend,
    nano_bin: &std::path::Path,
    nano_node: &str,
    stock_cmd: &str,
    stock_node: &str,
) -> Pair {
    let mut nano = GraphSide::on(backend, Implementation::NanoRos, nano_node);
    nano.spawn_nano_image(nano_bin, nano_node);
    nano.await_node();
    let mut stock = GraphSide::on(backend, Implementation::Stock, stock_node);
    stock.spawn_stock(stock_cmd, stock_node);
    stock.await_node();
    Pair::new(nano, stock)
}

// ── W2: parameters ──────────────────────────────────────────────────────────

/// nano-ros: the two-node parameter image, asked about `/alpha`. Stock: the
/// rclpy node declaring `/alpha`'s parameters.
fn param_pair(backend: Backend) -> Pair {
    let nano_bin = param_image(backend);
    backend.require();
    let peer = nros_tests::project_root()
        .join("packages/testing/nros-tests/fixtures/ros2-param-peer/param_peer.py");
    role_pair(
        backend,
        &nano_bin,
        "/alpha",
        &format!("python3 -u {} param_peer", peer.display()),
        "/param_peer",
    )
}

/// Ready once the side's `param list` shows `stepped`, i.e. its parameter
/// services are discovered.
fn params_discovered(pair: &Pair) {
    let c = pair.ask_until("param list {node}", SETTLE, |a| has_line(a, "stepped"));
    for (side, a) in [("nano-ros", &c.nano), ("stock", &c.stock)] {
        assert!(
            has_line(a, "stepped"),
            "the {side} node's parameter services were never discovered:\n{a}"
        );
    }
}

/// Matches stock: `ros2 param list`, `list --param-type`, `get`, `describe`,
/// `dump` and an accepted `set`, on declared parameters.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn declared_parameters_answer_ros2_param_as_stock_does(#[case] backend: Backend) {
    let pair = param_pair(backend);
    params_discovered(&pair);

    pair.ask("param list {node}")
        .assert_same("the declared parameter names");
    pair.ask("param list --param-type {node}")
        .assert_same("the declared parameter names and types");
    pair.ask("param get {node} rate")
        .assert_same("the value of an integer parameter");
    pair.ask("param get {node} stepped")
        .assert_same("the value of a range-constrained parameter");
    pair.ask("param describe {node} rate stepped")
        .assert_same("the descriptors of two declared parameters");
    pair.ask("param dump {node}")
        .assert_same("the dump of the declared parameters");
    pair.ask("param set {node} rate 11")
        .assert_same("an accepted set of a declared parameter");
    pair.ask_until("param get {node} rate", SETTLE, |a| has_line(a, "11"))
        .assert_same("the value read back after the set");
}

/// Matches stock: the six parameter services of a node, names and types, as
/// `ros2 service list -t` lists them.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn first_node_serves_the_six_parameter_services_as_stock_does(#[case] backend: Backend) {
    let pair = param_pair(backend);
    params_discovered(&pair);
    let own = |node: String| {
        move |a: &CliAnswer| has_line(a, &format!("{node}/set_parameters_atomically ["))
    };
    let c = pair
        .ask_each(
            "service list -t",
            SETTLE,
            own(pair.nano.node.clone()),
            own(pair.stock.node.clone()),
        )
        .filtered(|l| l.starts_with(&format!("{NODE_PLACEHOLDER}/")));
    assert_eq!(
        c.stock_text.lines().map(str::to_string).collect::<Vec<_>>(),
        parameter_service_lines(),
        "a stock node serves exactly the six parameter services.\n{}",
        c.report()
    );
    c.assert_same("the parameter services of a node");
}

/// Matches stock: each node of a two-node image serves the six parameter
/// services `ros2 node info` lists for a stock node.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn each_node_of_a_two_node_image_serves_the_parameter_services_as_stock_does(
    #[case] backend: Backend,
) {
    let mut pair = param_pair(backend);
    params_discovered(&pair);
    let ready = |a: &CliAnswer| has_line(a, "/get_parameter_types: ");
    for node in ["/alpha", "/beta"] {
        pair.nano.node = node.to_string();
        pair.ask_until("node info {node}", SETTLE, ready)
            .filtered(is_parameter_service_line)
            .assert_same(&format!(
                "the parameter services `ros2 node info` lists for node {node} of a \
                 two-node image"
            ));
    }
}

/// Matches stock: every node of a two-node image publishes its own
/// `/parameter_events`, as every stock node does.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn each_node_of_a_two_node_image_publishes_parameter_events_as_stock_does(
    #[case] backend: Backend,
) {
    let pair = param_pair(backend);
    params_discovered(&pair);

    // Graph-wide, so the publishers are read per side rather than diffed.
    let publishers = |side: &GraphSide, ready: &dyn Fn(&CliAnswer) -> bool| {
        let a = side.query_until("topic info -v /parameter_events", SETTLE, ready);
        let names: Vec<String> = a
            .output
            .lines()
            .filter_map(|l| l.strip_prefix("Node name: "))
            .filter(|n| !n.starts_with("_ros2cli_"))
            .map(|n| format!("/{}", n.trim()))
            .collect();
        (names, a)
    };
    let (stock_pubs, stock_answer) =
        publishers(&pair.stock, &|a| has_line(a, "Endpoint type: PUBLISHER"));
    assert!(
        stock_pubs.contains(&pair.stock.node),
        "a stock node publishes its own /parameter_events.\n{stock_answer}"
    );
    let (nano_pubs, nano_answer) = publishers(&pair.nano, &|a| {
        has_line(a, "Node name: alpha") && has_line(a, "Node name: beta")
    });
    for node in ["/alpha", "/beta"] {
        assert!(
            nano_pubs.iter().any(|n| n == node),
            "on {backend}, node {node} of a two-node image publishes /parameter_events, as \
             a stock node does.\n\nnano-ros answered:\n{nano_answer}\n\nstock ROS 2 \
             answered:\n{stock_answer}"
        );
    }
}

/// Matches stock: every node declares `use_sim_time` (bool, false), and
/// setting it true is accepted and subscribes the node's executor to `/clock`.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn use_sim_time_answers_ros2_param_as_stock_does(#[case] backend: Backend) {
    let pair = param_pair(backend);
    params_discovered(&pair);

    pair.ask("param get {node} use_sim_time")
        .assert_same("the value of `use_sim_time`");
    pair.ask("param set {node} use_sim_time true")
        .assert_same("an accepted set of `use_sim_time`");
    pair.ask_until("param get {node} use_sim_time", SETTLE, |a| {
        has_line(a, "True")
    })
    .assert_same("the value of `use_sim_time` read back after the set");
    pair.ask_until("topic info /clock", SETTLE, |a| {
        has_line(a, "Subscription count: 1")
    })
    .assert_same("the `/clock` subscription a true `use_sim_time` creates");
}

/// Matches stock: `GetParameters` and `DescribeParameters` naming an
/// undeclared parameter are answered with nothing, and `ros2 param get` of
/// that name exits 1.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn replies_for_an_undeclared_name_answer_as_stock_does(#[case] backend: Backend) {
    let pair = param_pair(backend);
    params_discovered(&pair);

    pair.ask_until(
        "service call {node}/get_parameters rcl_interfaces/srv/GetParameters '{names: [nope]}'",
        SETTLE,
        |a| has_line(a, "GetParameters_Response("),
    )
    .filtered(|l| l.contains("GetParameters_Response("))
    .assert_same("the GetParameters reply for an undeclared name");
    pair.ask("param get {node} nope")
        .assert_same("`ros2 param get` of an undeclared name, its output and exit status");
    pair.ask_until(
        "service call {node}/describe_parameters rcl_interfaces/srv/DescribeParameters \
         '{names: [nope]}'",
        SETTLE,
        |a| has_line(a, "DescribeParameters_Response("),
    )
    .filtered(|l| l.contains("DescribeParameters_Response("))
    .assert_same("the DescribeParameters reply for an undeclared name");
}

/// The stock rclcpp node the refusal reasons are compared against:
/// `turtlesim_node` (rclcpp's wording by user ruling, phase-556 W2).
fn rclcpp_reason_pair(backend: Backend) -> Pair {
    let nano_bin = param_image(backend);
    backend.require();
    require_stock_package("turtlesim");
    let pair = role_pair(
        backend,
        &nano_bin,
        "/alpha",
        "env QT_QPA_PLATFORM=offscreen ros2 run turtlesim turtlesim_node",
        "/turtlesim",
    );
    for (side, name) in [(&pair.nano, "stepped"), (&pair.stock, "background_r")] {
        let a = side.query_until("param list {node}", SETTLE, |a| has_line(a, name));
        assert!(
            has_line(&a, name),
            "the {} node's parameter services never listed `{name}`:\n{a}",
            side.implementation
        );
    }
    pair
}

/// Ask each side its own refusal query and compare the answers, with every
/// parameter name the two queries name read as `<param>`.
fn refusal_compared(pair: &Pair, nano_args: &str, stock_args: &str) -> Compared {
    let nano = pair
        .nano
        .query_until(nano_args, SETTLE, |a| !a.output.trim().is_empty());
    let stock = pair
        .stock
        .query_until(stock_args, SETTLE, |a| !a.output.trim().is_empty());
    for a in [&nano, &stock] {
        assert!(
            has_line(a, "failed: "),
            "`ros2 {}` was not refused:\n{a}",
            a.args
        );
    }
    let names: Vec<String> = [nano_args, stock_args]
        .iter()
        .filter_map(|q| q.split_whitespace().nth(3).map(str::to_string))
        .collect();
    compare(
        &format!("{nano_args}` / `ros2 {stock_args}"),
        nano,
        &pair.nano.node,
        stock,
        &pair.stock.node,
    )
    .mapped(move |l| {
        names.iter().fold(l.to_string(), |l, n| {
            l.replace(&format!("{{{n}}}"), "{<param>}")
                .replace(&format!("'{n}'"), "'<param>'")
        })
    })
}

/// Matches stock: the refusals of a set of an undeclared name, a set of the
/// wrong type, a set off the declared step and a delete of a statically typed
/// parameter, each with rclcpp's reason and exit status.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn refusals_answer_as_stock_does(#[case] backend: Backend) {
    let pair = rclcpp_reason_pair(backend);
    refusal_compared(&pair, "param set {node} nope 1", "param set {node} nope 1")
        .assert_same("the refusal of a set of an undeclared parameter");
    refusal_compared(
        &pair,
        "param set {node} rate hello",
        "param set {node} background_r hello",
    )
    .assert_same("the refusal of a set of an integer parameter to a string");
    refusal_compared(
        &pair,
        "param set {node} stepped 7",
        "param set {node} background_r 300",
    )
    .assert_same("the refusal of a set off the declared step");
    refusal_compared(
        &pair,
        "param delete {node} rate",
        "param delete {node} background_r",
    )
    .assert_same("the refusal of a delete of a statically typed parameter");
}

/// Matches stock: `ros2 param load` of a parameter file naming two declared
/// parameters: its report, and the values read back.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn param_load_answers_as_stock_does(#[case] backend: Backend) {
    let pair = param_pair(backend);
    params_discovered(&pair);
    let dir = tempfile::tempdir().expect("create a dir for the parameter file");
    let file = dir.path().join("params.yaml");
    std::fs::write(
        &file,
        "/**:\n  ros__parameters:\n    rate: 12\n    stepped: 15\n",
    )
    .expect("write the parameter file");

    pair.ask(&format!("param load {{node}} {}", file.display()))
        .assert_same("`ros2 param load` of a file naming two declared parameters");
    pair.ask_until("param get {node} rate", SETTLE, |a| has_line(a, "12"))
        .assert_same("the value of `rate` after the load");
    pair.ask_until("param get {node} stepped", SETTLE, |a| has_line(a, "15"))
        .assert_same("the value of `stepped` after the load");
}

// ── W3: service and action names and types ──────────────────────────────────

fn service_server_pair(backend: Backend) -> Pair {
    let nano_bin = workspace_image(
        "service-server",
        backend,
        || linux_pair_image("rust", "service-server", Rmw::Cyclonedds),
        || linux_pair_image("rust", "service-server", Rmw::Xrce),
    );
    backend.require();
    require_stock_package("demo_nodes_cpp");
    role_pair(
        backend,
        &nano_bin,
        "/add_server",
        "ros2 run demo_nodes_cpp add_two_ints_server",
        "/add_two_ints_server",
    )
}

/// Matches stock: `ros2 service list -t` for a node serving one service, the
/// six parameter services every node serves by default included.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn service_list_with_types_answers_as_stock_does(#[case] backend: Backend) {
    let pair = service_server_pair(backend);
    let complete = |a: &CliAnswer| {
        has_line(a, "/add_two_ints [")
            && a.output
                .lines()
                .filter(|l| is_parameter_service_line(l))
                .count()
                >= 6
    };
    let what = "the services of a node serving /add_two_ints";
    if backend == Backend::CycloneDds {
        // #5410, held: the nano-ros side lists `/add_two_ints` alone.
        let c = pair.ask_each(
            "service list -t",
            SETTLE,
            |a| has_line(a, "/add_two_ints ["),
            complete,
        );
        hold_gap(&c, what, |changed| {
            changed == cyclone_missing_parameter_service_lines(false)
        });
        return;
    }
    pair.ask_until("service list -t", SETTLE, complete)
        .assert_same(what);
}

fn action_server_pair(backend: Backend) -> Pair {
    let nano_bin = workspace_image(
        "action-server",
        backend,
        || linux_pair_image("rust", "action-server", Rmw::Cyclonedds),
        || linux_pair_image("rust", "action-server", Rmw::Xrce),
    );
    backend.require();
    require_stock_package("examples_rclcpp_minimal_action_server");
    role_pair(
        backend,
        &nano_bin,
        "/fibonacci_server",
        "ros2 run examples_rclcpp_minimal_action_server action_server_member_functions",
        "/minimal_action_server",
    )
}

/// Matches stock: `ros2 action list -t` and `ros2 action info -t` for a node
/// serving `/fibonacci`, and the hidden services and topics an action server
/// brings, with their types.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn action_names_and_types_answer_as_stock_does(#[case] backend: Backend) {
    let pair = action_server_pair(backend);
    pair.ask_until("action list -t", SETTLE, |a| has_line(a, "/fibonacci ["))
        .assert_same("the actions of a node serving /fibonacci");
    pair.ask_until("action info -t /fibonacci", SETTLE, |a| {
        has_line(a, "Action servers: 1")
    })
    .assert_same("the servers of /fibonacci");
    let action_part = || only_lines_containing(&["/fibonacci/_action/"]);
    pair.ask_until("service list -t --include-hidden-services", SETTLE, |a| {
        has_line(a, "/fibonacci/_action/send_goal [")
    })
    .filtered(action_part())
    .assert_same("the hidden services of /fibonacci");
    pair.ask_until("topic list -t --include-hidden-topics", SETTLE, |a| {
        has_line(a, "/fibonacci/_action/status [")
    })
    .filtered(action_part())
    .assert_same("the hidden topics of /fibonacci");
}

// ── W4: `ros2 node info` ────────────────────────────────────────────────────

/// A line of the interfaces every stock node has by default: `/rosout`,
/// `/parameter_events` and the six parameter services. Set aside where a test
/// measures something else; `default_node_interfaces_match_stock` compares
/// them itself.
fn is_default_node_interface_line(line: &str) -> bool {
    line.contains("/rosout: ")
        || line.contains("/parameter_events: ")
        || is_parameter_service_line(line)
}

/// `ros2 node info` prints a blank line under a section with no entries; the
/// section headers alone carry the layout.
fn node_info_lines(line: &str) -> bool {
    !line.trim().is_empty()
}

/// `ros2 node info {node}`, asked until the side lists `own`, with the
/// default node interfaces and blank lines set aside.
fn node_info_without_defaults(pair: &Pair, own: &str) -> Compared {
    pair.ask_until("node info {node}", SETTLE, |a| has_line(a, own))
        .filtered(node_info_lines)
        .filtered(|l| !is_default_node_interface_line(l))
}

fn talker_pair(backend: Backend) -> Pair {
    let nano_bin = talker_image(backend);
    backend.require();
    require_stock_package("demo_nodes_cpp");
    role_pair(
        backend,
        &nano_bin,
        "/talker",
        "ros2 run demo_nodes_cpp talker",
        "/talker",
    )
}

fn listener_pair(backend: Backend) -> Pair {
    let nano_bin = workspace_image(
        "listener",
        backend,
        || linux_pair_image("rust", "listener", Rmw::Cyclonedds),
        || linux_pair_image("rust", "listener", Rmw::Xrce),
    );
    backend.require();
    require_stock_package("demo_nodes_cpp");
    role_pair(
        backend,
        &nano_bin,
        "/listener",
        "ros2 run demo_nodes_cpp listener",
        "/listener",
    )
}

/// Matches stock: `ros2 node info` of a node publishing `/chatter`.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn node_info_of_a_publisher_answers_as_stock_does(#[case] backend: Backend) {
    let pair = talker_pair(backend);
    node_info_without_defaults(&pair, "/chatter: ")
        .assert_same("the interfaces of a node publishing /chatter");
}

/// Matches stock: `ros2 node info` of a node subscribing to `/chatter`.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn node_info_of_a_subscriber_answers_as_stock_does(#[case] backend: Backend) {
    let pair = listener_pair(backend);
    node_info_without_defaults(&pair, "/chatter: ")
        .assert_same("the interfaces of a node subscribing to /chatter");
}

/// Matches stock: `ros2 node info` of a node serving `/add_two_ints`.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn node_info_of_a_service_server_answers_as_stock_does(#[case] backend: Backend) {
    let pair = service_server_pair(backend);
    node_info_without_defaults(&pair, "/add_two_ints: ")
        .assert_same("the interfaces of a node serving /add_two_ints");
}

/// Matches stock: `ros2 node info` of a node with a client of
/// `/add_two_ints`. Neither side has a server, so both clients keep waiting.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn node_info_of_a_service_client_answers_as_stock_does(#[case] backend: Backend) {
    let nano_bin = workspace_image(
        "service-client",
        backend,
        || linux_pair_image("rust", "service-client", Rmw::Cyclonedds),
        || linux_pair_image("rust", "service-client", Rmw::Xrce),
    );
    backend.require();
    require_stock_package("demo_nodes_cpp");
    let pair = role_pair(
        backend,
        &nano_bin,
        "/add_client",
        "ros2 run demo_nodes_cpp add_two_ints_client",
        "/add_two_ints_client",
    );
    node_info_without_defaults(&pair, "/add_two_ints: ")
        .assert_same("the interfaces of a node calling /add_two_ints");
}

/// Matches stock: `ros2 node info` of a node serving the `/fibonacci` action.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn node_info_of_an_action_server_answers_as_stock_does(#[case] backend: Backend) {
    let pair = action_server_pair(backend);
    node_info_without_defaults(&pair, "/fibonacci: ")
        .assert_same("the interfaces of a node serving the /fibonacci action");
}

/// Matches stock: `ros2 node info` of a node with a client of the
/// `/fibonacci` action. Neither side has a server, so both clients keep
/// waiting.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn node_info_of_an_action_client_answers_as_stock_does(#[case] backend: Backend) {
    let nano_bin = workspace_image(
        "action-client",
        backend,
        || linux_pair_image("rust", "action-client", Rmw::Cyclonedds),
        || linux_pair_image("rust", "action-client", Rmw::Xrce),
    );
    backend.require();
    require_stock_package("examples_rclcpp_minimal_action_client");
    let pair = role_pair(
        backend,
        &nano_bin,
        "/fibonacci_client",
        "ros2 run examples_rclcpp_minimal_action_client action_client_member_functions",
        "/minimal_action_client",
    );
    node_info_without_defaults(&pair, "/fibonacci: ")
        .assert_same("the interfaces of a node calling the /fibonacci action");
}

/// The one line of `ros2 node info` in which a nano-ros node differs from a
/// stock one by design: the stock node's subscription to `/parameter_events`.
/// A nano-ros node does not make it (phase-556 W11; RFC-0036 "Graph
/// interfaces a node has by default"), as on zenoh.
const STOCK_ONLY_PARAMETER_EVENTS_SUBSCRIPTION: &str =
    "+     /parameter_events: rcl_interfaces/msg/ParameterEvent";

/// Matches stock but for the one line allowed by design (see
/// [`STOCK_ONLY_PARAMETER_EVENTS_SUBSCRIPTION`]): the interfaces a node has by
/// default, as `ros2 node info` lists them: `/rosout` and `/parameter_events`
/// published, and the six parameter services.
///
/// On Cyclone DDS the workspace images create none of them (#5410),
/// held in expected-failure form.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn default_node_interfaces_match_stock(#[case] backend: Backend) {
    let pair = listener_pair(backend);
    // Each side is read once it lists every default interface it has, so a
    // half-discovered node is not compared.
    let stock_ready = |a: &CliAnswer| {
        has_line(a, "/chatter: ")
            && has_line(a, "/rosout: ")
            && a.output.matches("/parameter_events: ").count() == 2
            && PARAMETER_SERVICES
                .iter()
                .all(|(s, _)| has_line(a, &format!("/{s}: ")))
    };
    let nano_ready = |a: &CliAnswer| {
        has_line(a, "/chatter: ")
            && (backend == Backend::CycloneDds
                || (has_line(a, "/rosout: ")
                    && has_line(a, "/parameter_events: ")
                    && PARAMETER_SERVICES
                        .iter()
                        .all(|(s, _)| has_line(a, &format!("/{s}: ")))))
    };
    let c = pair
        .ask_each("node info {node}", SETTLE, nano_ready, stock_ready)
        .filtered(node_info_lines);
    let what = "the interfaces a node has by default";
    if backend == Backend::CycloneDds {
        // #5410, held: the nano-ros side lists `/chatter` alone.
        hold_gap(&c, what, |changed| {
            let mut expected = vec![
                STOCK_ONLY_PARAMETER_EVENTS_SUBSCRIPTION.to_string(),
                "+     /parameter_events: rcl_interfaces/msg/ParameterEvent".to_string(),
                "+     /rosout: rcl_interfaces/msg/Log".to_string(),
            ];
            expected.extend(cyclone_missing_parameter_service_lines(true));
            changed == expected
        });
        return;
    }
    let diff = c.diff().unwrap_or_default();
    assert_eq!(
        changed_lines(&diff),
        [STOCK_ONLY_PARAMETER_EVENTS_SUBSCRIPTION],
        "{what}: on {backend}, a nano-ros node lists every default interface a stock node \
         does but the `/parameter_events` subscription, which it does not make by design.\n{}",
        c.report()
    );
}

// ── W5: `ros2 topic list -t` ────────────────────────────────────────────────

/// Matches stock: `ros2 topic list -t` on a graph holding a node publishing
/// `/chatter`, and on one holding a node subscribing to it.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn topic_list_with_types_answers_as_stock_does(#[case] backend: Backend) {
    for (pair, role) in [
        (talker_pair(backend), "publishing"),
        (listener_pair(backend), "subscribing to"),
    ] {
        pair.ask_until("topic list -t", SETTLE, |a| has_line(a, "/chatter ["))
            .assert_same(&format!(
                "the topics of a graph with a node {role} /chatter"
            ));
    }
}

// ── W6: QoS as the graph reports it ─────────────────────────────────────────

/// `History (Depth): KEEP_LAST (10)` -> `History (Depth): KEEP_LAST`: the two
/// examples declare different depths, which is a difference in the examples.
fn without_history_depth(line: &str) -> String {
    match line.split_once("History (Depth): ") {
        Some((head, policy)) => format!(
            "{head}History (Depth): {}",
            policy.split(" (").next().unwrap_or(policy)
        ),
        None => line.to_string(),
    }
}

/// Matches stock, but for the depth: the QoS `ros2 topic info -v` reports for
/// a default-QoS publisher and a default-QoS subscription of `/chatter`.
#[rstest]
#[case::cyclonedds(Backend::CycloneDds)]
#[case::xrce(Backend::Xrce)]
fn default_qos_reads_as_stock_does(#[case] backend: Backend) {
    for (pair, endpoint) in [
        (talker_pair(backend), "PUBLISHER"),
        (listener_pair(backend), "SUBSCRIPTION"),
    ] {
        pair.ask_until("topic info -v /chatter", SETTLE, |a| {
            has_line(a, &format!("Endpoint type: {endpoint}"))
        })
        .filtered(without_lines_containing(&["GID:"]))
        .mapped(without_history_depth)
        .assert_same(&format!(
            "the QoS of a default-QoS {} /chatter",
            if endpoint == "PUBLISHER" {
                "publisher of"
            } else {
                "subscription to"
            }
        ));
    }
}

/// Binds this binary's cases to its `interop::CELLS` rows.
#[test]
fn cases_bound_to_interop_cells() {
    #[allow(unused_imports)]
    use nros_tests::matrix::{Lang::*, PlatformId::*, Rmw::*, Workload::*};
    nros_tests::interop::assert_test_bound(
        "ros2_cli_parity_dds_interop",
        &[(Linux, Rust, Cyclonedds, Graph), (Linux, Rust, Xrce, Graph)],
    );
}
