//! GitHub #6840 — the action GetResult reply's LAYOUT, witnessed by a stock peer.
//!
//! ROS 2 encodes `<Action>_GetResult_Response` as ONE CDR stream,
//! `{int8 status; Result result}`: the result's first member sits right after
//! the status, aligned by its own type, and every later member aligns relative
//! to the stream's origin. nano-ros used to write status + pad + a result
//! serialized ON ITS OWN, and its client cut the reply at a fixed offset and
//! decoded the result as a second stream. Both agree with ROS only for a
//! result whose first member is 4-byte aligned and, under XCDR1 (Humble), that
//! holds no 8-byte member — which is exactly `example_interfaces/Fibonacci`, so
//! `ros2_action_e2e`'s cells passed throughout.
//!
//! These cells use the stock Humble type `test_msgs/action/NestedMessage`,
//! whose result is `{Builtins; test_msgs/BasicTypes; builtin_interfaces/Time}`.
//! `BasicTypes` carries `float64` / `int64` / `uint64` members, and under XCDR1
//! those land 4 bytes apart in the two layouts — so a wrong encoding (server
//! side) or a wrong decoding (client side) shows up as wrong NUMBERS in exactly
//! those fields, never as an error. Every assertion below is therefore on
//! values, and the values are distinct so a member read from its neighbour's
//! offset cannot happen to be right.
//!
//! Both directions, both backends — the server's encode and the client's
//! decode are separate code, and the Cyclone and zenoh paths share none of the
//! wire code beneath them. Interop cells:
//! `native-action-layout-rust-{cyclone,zenoh}-{r2n,n2r}`.
//!
//! The setup (domains, router, DDS isolation, discovery gate) is
//! `ros2_action_e2e.rs`'s, for that file's reasons; see it for the long form.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use nros_tests::{
    fixtures::{self, RequireFixture},
    output::NESTED_RESULT_PREFIX,
    process::ManagedProcess,
    ros_env::{HostRosEnv, Middleware, RosEnv},
    ros2::{DEFAULT_ROS_DISTRO, is_ros2_package_available, require_ros2, require_ros2_cyclonedds},
};

/// The action both directions serve.
const ACTION: &str = "/nested";

/// The stock interface package that defines the action type.
const TYPE_PKG: &str = "test_msgs";

/// The values every result in this file carries — the nano-ros server
/// (`bins/nested-action-server`'s `known_result`) and the rclpy server below
/// both return them. `(member, value as the `ros2` CLI prints it)`.
const EXPECTED_MEMBERS: &[(&str, &str)] = &[
    ("float64_value", "1.5"),
    ("int64_value", "-42"),
    ("uint64_value", "7"),
    ("float32_value", "2.5"),
    ("int8_value", "-3"),
    ("bool_value", "true"),
];

/// The `NESTED_RESULT` line the nano-ros client prints for those values.
fn expected_client_line() -> String {
    format!(
        "{NESTED_RESULT_PREFIX} float64=1.5 int64=-42 uint64=7 bool=true int8=-3 float32=2.5 sec=17"
    )
}

/// Fail — naming the package and its apt name — when the ROS install lacks
/// `test_msgs`. Without this the absence lands as a failed `send_goal` or a
/// Python `ModuleNotFoundError`, i.e. an unprovisioned host reported as a
/// layout red (`ros2_action_e2e`'s peer-package guard, one package over).
fn require_test_msgs() {
    if !is_ros2_package_available(DEFAULT_ROS_DISTRO, TYPE_PKG) {
        nros_tests::unmet!(
            "ROS 2 interface package `{TYPE_PKG}` not installed — it defines \
             test_msgs/action/NestedMessage, the type every #6840 layout cell \
             uses (apt: ros-{DEFAULT_ROS_DISTRO}-test-msgs; \
             `[prereq.ros-interface-packages]` in nros-sdk-index.toml)"
        );
    }
}

/// Every case runs on the host. Issue 1685 — a lane with no linux coordinate
/// deselects before any ROS probe.
fn require_linux_lane() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::Linux],
        "the #6840 action layout cells",
    );
}

/// Single-quote a string for the shell `RosEnv::run` builds.
fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Block until [`ACTION`]'s `send_goal` service is on the bus, and FAIL —
/// naming discovery — if it never gets there. Asked through
/// `ros2 service list --no-daemon` for the reason `ros2_action_e2e`'s
/// `await_fibonacci_action` gives (issues 1691/1342: `ros2 action list` cannot
/// take `--no-daemon`, and the daemon answers from a stale discovery config).
fn await_nested_action(env: &HostRosEnv, whose: &str) {
    let send_goal = format!("{ACTION}/_action/send_goal");
    let query =
        nros_tests::ros2::ros2_query_cmd("true", 10, "service list --include-hidden-services");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last;
    loop {
        last = env
            .run_text(&query)
            .unwrap_or_else(|e| format!("<`ros2 service list` failed: {e}>"));
        if last.lines().any(|l| l.trim() == send_goal) {
            return;
        }
        if last.contains("unrecognized arguments")
            || last.contains("ros2: error:")
            || last.starts_with("<`ros2 service list` failed:")
        {
            panic!("`ros2 service list` could not run, so discovery was never measured:\n{last}");
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    panic!(
        "the {whose} `{ACTION}` action's `{send_goal}` service never appeared in \
         `ros2 service list --no-daemon --include-hidden-services` within 20 s, so a \
         failed goal below would be a discovery failure, not a layout one. Last \
         listing:\n{last}"
    );
}

/// `ros2 action send_goal` a default goal to the nano-ros server and assert the
/// RESULT section carries [`EXPECTED_MEMBERS`].
fn assert_stock_client_decodes_the_nano_ros_result(
    env: &HostRosEnv,
    server: &mut std::process::Child,
    backend: &str,
) {
    await_nested_action(env, "nano-ros");
    let deadline = nros_tests::process::deadline(60);
    let out = env
        .run(&format!(
            "{deadline} ros2 action send_goal {ACTION} test_msgs/action/NestedMessage '{{}}'"
        ))
        .expect("run ros2 action send_goal");
    let died = server.try_wait().ok().flatten();
    let _ = server.kill();
    let _ = server.wait();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(
        died.is_none(),
        "the nano-ros {backend} action server exited on its own ({died:?}) before \
         the goal finished — the output below is about a dead peer, not about the \
         reply layout.\n{text}"
    );
    assert!(
        text.contains("Goal accepted"),
        "a stock client must get the goal ACCEPTED before a result can say \
         anything about its layout.\n{text}"
    );
    assert!(
        text.contains("SUCCEEDED"),
        "the goal must reach SUCCEEDED — the status is the reply's first byte, \
         so it decodes even when the result after it does not.\n{text}"
    );
    // Only the RESULT section: the goal `ros2` echoes before sending is all
    // zeros, so a whole-output search cannot be fooled by it today — but the
    // values are only evidence when they come from the reply.
    let result = text
        .split_once("Result:")
        .map(|(_, r)| r)
        .unwrap_or_else(|| panic!("`ros2 action send_goal` printed no `Result:` section.\n{text}"));
    for (member, value) in EXPECTED_MEMBERS {
        let want = format!("{member}: {value}");
        assert!(
            result.lines().any(|l| l.trim() == want),
            "the stock client decoded `{member}` as something other than {value} — the \
             nano-ros GetResult reply is not ROS 2's one-stream \
             `{{int8 status; Result result}}` (GitHub #6840; under XCDR1 the 8-byte \
             members are the ones that move). Expected a line `{want}` in:\n{result}"
        );
    }
    assert!(
        result.lines().any(|l| l.trim() == "sec: 17"),
        "`nested_different_pkg.sec` (the result's LAST member) must decode as 17.\n{result}"
    );
}

/// The stock rclpy server for the n2r direction: accepts every goal and
/// succeeds it with [`EXPECTED_MEMBERS`] (and `nested_different_pkg.sec = 17`)
/// — the same values `bins/nested-action-server` returns.
const RCLPY_NESTED_SERVER: &str = r#"
import rclpy
from rclpy.node import Node
from rclpy.action import ActionServer
from test_msgs.action import NestedMessage

class Server(Node):
    def __init__(self):
        super().__init__('nested_action_server')
        self._srv = ActionServer(self, NestedMessage, '/nested', self.execute)
        print('SERVER READY', flush=True)
    def execute(self, goal_handle):
        goal_handle.succeed()
        r = NestedMessage.Result()
        r.nested_field_no_pkg.duration_value.sec = 3
        r.nested_field_no_pkg.duration_value.nanosec = 4
        r.nested_field_no_pkg.time_value.sec = 5
        r.nested_field_no_pkg.time_value.nanosec = 6
        b = r.nested_field
        b.bool_value = True
        b.byte_value = bytes([11])
        b.char_value = 65
        b.float32_value = 2.5
        b.float64_value = 1.5
        b.int8_value = -3
        b.uint8_value = 200
        b.int16_value = -300
        b.uint16_value = 400
        b.int32_value = -50000
        b.uint32_value = 60000
        b.int64_value = -42
        b.uint64_value = 7
        r.nested_different_pkg.sec = 17
        r.nested_different_pkg.nanosec = 18
        print('SERVER DONE', flush=True)
        return r

rclpy.init()
node = Server()
rclpy.spin(node)
"#;

/// Start [`RCLPY_NESTED_SERVER`] on `env`'s bus.
fn spawn_rclpy_nested_server(env: &HostRosEnv) -> nros_tests::ros_env::RosPeer {
    let deadline = nros_tests::process::deadline(120);
    env.spawn(
        "rclpy-nested",
        &format!("{deadline} python3 - <<'NROS_PYEOF'\n{RCLPY_NESTED_SERVER}\nNROS_PYEOF"),
    )
    .expect("start the stock rclpy NestedMessage action server")
}

/// Run the nano-ros client until it prints its `NESTED_RESULT` line, and
/// assert the line carries exactly the stock server's values.
fn assert_nano_ros_client_decodes_the_stock_result(
    client: Command,
    server: &mut nros_tests::ros_env::RosPeer,
    backend: &str,
) {
    let mut client = ManagedProcess::spawn_command(client, "nested-action-client")
        .expect("start the nano-ros NestedMessage action client");
    // Returns as soon as the line is printed (the client keeps running), or
    // with everything it read when the 45 s run out.
    let text = client.collect_until(NESTED_RESULT_PREFIX, Duration::from_secs(45));
    client.kill();
    let peer_alive = server.is_running();

    assert!(
        peer_alive,
        "the stock rclpy {backend} action server exited before the goal finished — \
         the client output below is about a dead peer, not about the reply \
         layout.\n{text}"
    );
    let line = text
        .lines()
        .find(|l| l.contains(NESTED_RESULT_PREFIX))
        .unwrap_or_else(|| {
            panic!(
                "the nano-ros client printed no `{NESTED_RESULT_PREFIX}` line within 45 s: \
                 no result reached its result callback.\n{text}"
            )
        });
    let want = expected_client_line();
    assert!(
        line.trim_end().ends_with(&want),
        "the nano-ros client decoded a stock server's NestedMessage result wrongly — \
         it must decode the reply as ONE stream `{{int8 status; Result result}}` \
         (GitHub #6840; under XCDR1 the float64/int64/uint64 members are the ones a \
         second-stream decode misplaces).\n  want: {want}\n  got:  {line}\n{text}"
    );
}

/// A stock `ros2 action send_goal` decodes the nano-ros server's
/// `NestedMessage` result, over Cyclone DDS.
///
/// Interop cell: `native-action-layout-rust-cyclone-r2n`.
#[test]
fn a_stock_client_decodes_a_nested_result_from_the_nano_ros_server() {
    require_linux_lane();
    require_ros2_cyclonedds();
    require_test_msgs();

    let server_bin = fixtures::build_nested_action_server(fixtures::Rmw::Cyclonedds)
        .require("native rust cyclonedds nested-action-server");

    let domain = nros_tests::unique_ros_domain_id();
    let mut server_cmd = Command::new(server_bin);
    server_cmd
        .env("RUST_LOG", "info")
        .env("RMW_IMPLEMENTATION", "rmw_cyclonedds_cpp")
        .env("ROS_DOMAIN_ID", domain.to_string());
    // Issue 1137 — the same loopback pin the `HostRosEnv` peer gets.
    nros_tests::dds_isolation::apply_to_command(&mut server_cmd);
    let mut server = server_cmd
        .spawn()
        .expect("start the nano-ros nested action server");

    let env = HostRosEnv::new(
        DEFAULT_ROS_DISTRO,
        Middleware::Cyclonedds { domain_id: domain },
    );
    assert_stock_client_decodes_the_nano_ros_result(&env, &mut server, "cyclonedds");
}

/// The nano-ros client decodes a stock rclpy server's `NestedMessage` result,
/// over Cyclone DDS.
///
/// Interop cell: `native-action-layout-rust-cyclone-n2r`.
#[test]
fn the_nano_ros_client_decodes_a_nested_result_from_a_stock_server() {
    require_linux_lane();
    require_ros2_cyclonedds();
    require_test_msgs();

    let client_bin = fixtures::build_nested_action_client(fixtures::Rmw::Cyclonedds)
        .require("native rust cyclonedds nested-action-client");

    let domain = nros_tests::unique_ros_domain_id();
    let env = HostRosEnv::new(
        DEFAULT_ROS_DISTRO,
        Middleware::Cyclonedds { domain_id: domain },
    );
    let mut server = spawn_rclpy_nested_server(&env);
    await_nested_action(&env, "stock rclpy");

    // Through the ROS env, like `ros2_action_e2e`'s Cyclone client: that env
    // carries the domain and the loopback-pinned `CYCLONEDDS_URI` (issue 1009),
    // so both sides sit on one bus. The deadline bounds a client that never
    // discovers the server; `collect_until` returns well before it.
    let client = env.shell(&format!(
        "RUST_LOG=info {} {}",
        nros_tests::process::deadline(60),
        shell_escape(&client_bin.to_string_lossy())
    ));
    assert_nano_ros_client_decodes_the_stock_result(client, &mut server, "cyclonedds");
}

// ── the same two directions over zenoh ─────────────────────────────────────
//
// A per-case `rmw_zenohd` on an ephemeral port, ROS domain 0, no
// `dds_isolation` — each for `ros2_action_e2e.rs`'s reasons (its zenoh block):
// the nano side's domain is a compile-time bake the host fixtures leave at 0,
// and there is no RTPS participant to pin.

/// The ROS domain the zenoh cases run on — `ros2_action_e2e`'s
/// `ZENOH_CELL_DOMAIN`, for the same reason.
const ZENOH_CELL_DOMAIN: u8 = 0;

/// A `HostRosEnv` whose `ros2` commands speak `rmw_zenoh_cpp` through `locator`.
fn zenoh_env(locator: &str) -> HostRosEnv {
    HostRosEnv::new(
        DEFAULT_ROS_DISTRO,
        Middleware::Zenoh {
            locator: locator.to_string(),
            domain_id: ZENOH_CELL_DOMAIN,
        },
    )
}

/// A stock `ros2 action send_goal` decodes the nano-ros server's
/// `NestedMessage` result, over zenoh.
///
/// Interop cell: `native-action-layout-rust-zenoh-r2n`.
#[test]
fn a_stock_client_decodes_a_nested_result_from_the_nano_ros_server_over_zenoh() {
    require_linux_lane();
    require_ros2();
    require_test_msgs();

    let server_bin = fixtures::build_nested_action_server(fixtures::Rmw::Zenoh)
        .require("native rust zenoh nested-action-server");

    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let locator = router.locator();
    let mut server = Command::new(server_bin)
        .env("RUST_LOG", "info")
        .env("NROS_LOCATOR", &locator)
        .spawn()
        .expect("start the nano-ros zenoh nested action server");

    let env = zenoh_env(&locator);
    assert_stock_client_decodes_the_nano_ros_result(&env, &mut server, "zenoh");
}

/// The nano-ros client decodes a stock rclpy server's `NestedMessage` result,
/// over zenoh.
///
/// Interop cell: `native-action-layout-rust-zenoh-n2r`.
#[test]
fn the_nano_ros_client_decodes_a_nested_result_from_a_stock_server_over_zenoh() {
    require_linux_lane();
    require_ros2();
    require_test_msgs();

    let client_bin = fixtures::build_nested_action_client(fixtures::Rmw::Zenoh)
        .require("native rust zenoh nested-action-client");

    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let locator = router.locator();
    let env = zenoh_env(&locator);
    let mut server = spawn_rclpy_nested_server(&env);
    await_nested_action(&env, "stock rclpy");

    // Spawned directly, not under `source setup.bash`: the nano side needs
    // only `NROS_LOCATOR` (`ros2_action_e2e`'s zenoh client, same reason).
    let mut client = nros_tests::process::deadline_command(60, client_bin);
    client.env("RUST_LOG", "info").env("NROS_LOCATOR", &locator);
    assert_nano_ros_client_decodes_the_stock_result(client, &mut server, "zenoh");
}

// Bind this file to `interop::CELLS`. Directions collapse (`interop::coords_for`),
// so each BACKEND is one entry: four cells, two coordinates. Needs no fixtures
// and no ROS 2 — it runs in tier 1.
#[test]
fn cases_bound_to_interop_cells() {
    #[allow(unused_imports)]
    use nros_tests::matrix::{Lang::*, PlatformId::*, Rmw::*, Workload::*};
    nros_tests::interop::assert_test_bound(
        "ros2_action_layout_e2e",
        &[
            (Linux, Rust, Cyclonedds, Action),
            (Linux, Rust, Zenoh, Action),
        ],
    );
}
