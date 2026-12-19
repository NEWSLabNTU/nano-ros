//! Issue 0352 / phase-324 — THE interop & bridge test-intent list.
//!
//! [`crate::matrix::CELLS`] enumerates baked, self-contained cells. Interop and
//! bridge cells are a different shape: a nano side that is BUILT, plus an
//! ephemeral PEER (a stock ROS 2 node, an XRCE Agent, another nano bridge) and a
//! DIRECTION. `Cell` cannot carry a peer or a direction, so these cells live
//! here in the formulation their shape needs — an [`InteropCell`] wrapping the
//! nano [`Cell`] with `build` / `peer` / `dir` / `test`.
//!
//! The correspondence between what is TESTED (this list + `matrix::CELLS`), what
//! is BUILT (each cell's [`BuildChannel`], recipe named not invoked — the three
//! channels build DIFFERENTLY on purpose, issue 0352 non-goal: no unifier) and
//! what RUNS (each cell's `test`) is one [`Binding`] per cell, gated in
//! `tests/matrix_fixture_coverage.rs` (G1 coverage, G2 build-coord match, G3
//! tier, G4 peer-decl). A cell whose declared `(lang, rmw)` disagrees with the
//! fixture its test builds — the issue 0341 defect-2 drift class — is a gate
//! failure, not a silent pass.
//!
//! NOT modelled here: the docker per-edition harness (`ros_editions_e2e.rs`).
//! That is the ROS-edition axis (a per-run global, issue 0327), not a matrix
//! cell — it has no baked nano fixture in this list.

use crate::matrix::{Cell, Kind, PlatformId, Rmw, TestCell, Tier};

/// Which build channel produces an interop/bridge cell's NANO side.
///
/// The channels build differently on purpose; a channel only declares which
/// platform it can produce, so G2 can reject a cell pointed at a channel that
/// cannot build its coordinate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BuildChannel {
    /// Native example / workspace-entry binaries (`just linux build-fixtures`
    /// families). Host platform only.
    LinuxFixtures,
    /// Zephyr workspace entry or example leaf via the west leaves lane
    /// (`scripts/build/zephyr-fixture-leaves.sh`, driven by `just zephyr
    /// build-fixtures`).
    ///
    /// One channel, two BOARDS. The lane emits `native_sim/native/64` leaves and
    /// `mps2_an385` leaves from the same manifest loop, so both
    /// `PlatformId::ZephyrNativeSim` and `PlatformId::ZephyrQemuCortexM` are
    /// producible here (phase-441 W1) — the board is a row field, not a channel.
    ZephyrWestLeaves,
    /// FreeRTOS workspace entry cross-built for MPS2-AN385 (Cortex-M3) by
    /// `just freertos build-fixtures` — `scripts/build/workspace-fixtures-build.sh
    /// freertos <lang>`, driven off the `platform = "freertos"` rows of
    /// `examples/fixtures.toml`. The artifact is an ELF QEMU boots; the guest's
    /// lwIP stack dials the baked `tcp/10.0.2.2:<port>` locator through the
    /// slirp gateway (phase-441 W3; QEMU's own network, RFC-0103 D10).
    FreertosMps2Fixtures,
}

impl BuildChannel {
    /// The `just` recipe that builds this channel's artifacts — NAMED, not
    /// invoked. Gated against the justfile by G2 the way `PlatformId::just_module`
    /// is by `every_just_module_is_declared_by_the_justfile`.
    pub const fn build_recipe(self) -> &'static str {
        match self {
            BuildChannel::LinuxFixtures => "just linux build-fixtures",
            BuildChannel::ZephyrWestLeaves => "just zephyr build-fixtures",
            BuildChannel::FreertosMps2Fixtures => "just freertos build-fixtures",
        }
    }

    /// The `just` module the recipe lives under (what G2 checks exists).
    pub const fn just_module(self) -> &'static str {
        match self {
            BuildChannel::LinuxFixtures => "linux",
            BuildChannel::ZephyrWestLeaves => "zephyr",
            BuildChannel::FreertosMps2Fixtures => "freertos",
        }
    }

    /// Can this channel build the given platform? The G2 coord check: a cell
    /// whose platform this channel cannot produce is a mis-declared binding.
    pub const fn builds_platform(self, p: PlatformId) -> bool {
        match self {
            BuildChannel::LinuxFixtures => matches!(p, PlatformId::Linux),
            BuildChannel::ZephyrWestLeaves => matches!(
                p,
                PlatformId::ZephyrNativeSim | PlatformId::ZephyrQemuCortexM
            ),
            BuildChannel::FreertosMps2Fixtures => matches!(p, PlatformId::FreertosMps2),
        }
    }
}

/// The ephemeral peer a cell runs against. DECLARED, never built. A bridge names
/// BOTH endpoints.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Peer {
    /// A stock ROS 2 node of the run's edition (`NROS_ROS_EDITION`), speaking
    /// `rmw` (`rmw_zenoh_cpp` / `rmw_cyclonedds_cpp`).
    RosEdition(Rmw),
    /// nano XRCE client → micro-XRCE-DDS Agent → `rmw_fastrtps_cpp`.
    XrceAgent,
    /// nano declarative bridge: `ingress` rmw in → `egress` rmw out, then a ROS 2
    /// peer on the egress side.
    NanoBridge { ingress: Rmw, egress: Rmw },
}

impl Peer {
    /// True if the peer is internally consistent for `cell` (G4). For a
    /// single-RMW peer the rmw matches the cell; a bridge's `ingress` matches the
    /// cell's declared rmw (the nano side dials the ingress).
    pub fn consistent_with(self, cell: &Cell) -> bool {
        match self {
            Peer::RosEdition(rmw) => rmw == cell.rmw,
            // The XRCE Agent bridges nano-XRCE ⇄ fastrtps; the cell's rmw is Xrce.
            Peer::XrceAgent => matches!(cell.rmw, Rmw::Xrce),
            // A bridge cell's rmw is the INGRESS the nano side speaks.
            Peer::NanoBridge { ingress, egress } => ingress == cell.rmw && ingress != egress,
        }
    }
}

/// Which way data flows across the interop boundary.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Dir {
    /// nano-ros node → ROS 2 peer (nano is source / client).
    NanoToRos,
    /// ROS 2 peer → nano-ros node (nano is sink / server).
    RosToNano,
    /// Both directions in one test.
    BiDir,
}

/// One interop/bridge cell: the built nano side plus its peer, direction, build
/// channel and the test that runs it.
#[derive(Copy, Clone, Debug)]
pub struct InteropCell {
    /// Stable name, e.g. `"zephyr-qos-rust-zenoh"`. The `Binding` key.
    pub id: &'static str,
    /// The nano side. `cell.kind` is [`Kind::Interop`] or [`Kind::Bridge`];
    /// `cell.platform/lang/rmw/workload/tier` describe the built artifact.
    pub cell: Cell,
    /// How the nano side is built.
    pub build: BuildChannel,
    /// The ephemeral peer it runs against.
    pub peer: Peer,
    /// Data-flow direction.
    pub dir: Dir,
    /// The test binary (`cargo test --test <name>`) that runs this cell. A
    /// [`Tier::CarveOut`] cell that nothing runs carries [`NO_TEST`].
    pub test: &'static str,
}

/// Interop cells (by `InteropCell::id`) that pair a slirp-guest nano side with a
/// Cyclone peer and build BOTH halves from a [`crate::dds_isolation::CycloneSlirpPair`]. A cell
/// may join only by actually using the pair, which is what `dds_isolation`'s
/// `no_runnable_cyclone_interop_cell_puts_its_nano_side_behind_slirp` holds
/// (issue 1251). phase-441 W6's cell does: its test starts the host half from
/// the pair, and `the_bringup_bakes_the_pairs_guest_half` holds the image's
/// baked guest half to it.
pub const SLIRP_PAIR_CELLS: &[&str] = &[
    "freertos-an536-pubsub-cpp-cyclone-n2r",
    "freertos-an536-pubsub-cpp-cyclone-r2n",
    "native-slirp-pubsub-cpp-cyclone-n2r",
];

/// `test` sentinel for a carved-out cell no test runs.
pub const NO_TEST: &str = "(carved-out — no runtime lane)";

impl TestCell for InteropCell {
    fn cell(&self) -> &Cell {
        &self.cell
    }
}

/// The correspondence row for one runnable test: which cell, built by which
/// recipe, run by which test. The row NAMES the recipes — it does not build or
/// run. This is the issue-0352 SSoT that ties BUILD and TEST together without
/// unifying either.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub cell_id: &'static str,
    pub build_recipe: &'static str,
    pub test_recipe: &'static str,
}

impl InteropCell {
    /// The binding row for this cell.
    pub fn binding(&self) -> Binding {
        Binding {
            cell_id: self.id,
            build_recipe: self.build.build_recipe(),
            test_recipe: self.test,
        }
    }
}

const fn ic(
    id: &'static str,
    cell: Cell,
    build: BuildChannel,
    peer: Peer,
    dir: Dir,
    test: &'static str,
) -> InteropCell {
    InteropCell {
        id,
        cell,
        build,
        peer,
        dir,
        test,
    }
}

// Shorthand for the seed table.
use crate::matrix::{Lang::*, PlatformId::*, Rmw::*, Tier::*, Workload::*};
use BuildChannel::*;
use Dir::*;
use Kind::{Bridge, Interop};
use Peer::*;

/// Build a nano `Cell` for an interop/bridge row inline — the interop list is
/// the SSoT for these coordinates now, so it constructs its own cells rather
/// than referencing rows removed from `matrix::CELLS`.
const fn c(
    platform: PlatformId,
    lang: crate::matrix::Lang,
    rmw: Rmw,
    workload: crate::matrix::Workload,
    kind: Kind,
    tier: Tier,
) -> Cell {
    Cell {
        platform,
        lang,
        rmw,
        workload,
        kind,
        tier,
        config: &[],
    }
}

/// THE interop & bridge cells (issue 0352 / phase-324). Moved out of
/// `matrix::CELLS` verbatim (the 6 native ROS-2 interop cells, the zephyr QoS
/// interop pair, the native lifecycle interop cell, the 2 declarative bridge
/// cells), now carrying their peer / direction / build channel / test.
#[rustfmt::skip]
pub const CELLS: &[InteropCell] = &[
    // ── Native nano ↔ stock ROS 2 (host), zenoh + cyclone ───────────────
    // tests/interop_e2e.rs — nano example bins vs `ros2 topic`/`ros2 service`.
    ic("native-pubsub-rust-zenoh-n2r",
       c(Linux, Rust, Zenoh, Pubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "interop_e2e"),
    ic("native-service-rust-zenoh-r2n",
       c(Linux, Rust, Zenoh, Service, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "interop_e2e"),
    // issue 2148 — the C++ service client against a stock server: its nano
    // side is `bins/service-info-client-cpp` (fixture row
    // `service-info-client-cpp-zenoh`), which reads each reply's
    // `rmw_request_id_t` through `PollClient::take_response`.
    ic("native-service-cpp-zenoh-n2r",
       c(Linux, Cpp, Zenoh, Service, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "interop_e2e"),
    // phase-433 W3 — the cyclone half is C, not Rust. `interop_e2e`'s three
    // cyclone cases spawn `nano_cyclone_c_binary(...)`: `c_talker`,
    // `c_listener`, `c_service_server` out of `examples/linux/c/`. These rows
    // said Rust, `scenario_coord` returned `Lang::Rust` unconditionally, and
    // the per-case tripwire compared the two — so the language axis was
    // inverted and agreed with itself. The vacated Rust/Cyclonedds shapes are
    // carved below.
    ic("native-pubsub-c-cyclone-n2r",
       c(Linux, C, Cyclonedds, Pubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), NanoToRos, "interop_e2e"),
    ic("native-service-c-cyclone-r2n",
       c(Linux, C, Cyclonedds, Service, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), BiDir, "interop_e2e"),
    // The shapes the two rows above used to claim. Recorded rather than
    // dropped because the artifacts EXIST — `examples/linux/rust/{talker,
    // listener,service-server,service-client}` all have `linux/rust/cyclonedds`
    // rows in `examples/fixtures.toml` — so the absence is a missing lane, not
    // a missing build, and nothing else in the tree would say so. Rust ↔
    // stock-ROS-2 over Cyclone is not wholly unproven: `native-graph-rust-
    // cyclone-r2n` runs that pairing for the Graph workload. Delivery is what
    // has never been run.
    ic("native-pubsub-rust-cyclone-n2r-CARVED",
       c(Linux, Rust, Cyclonedds, Pubsub, Interop,
         CarveOut("no Rust/Cyclonedds pubsub-interop lane; interop_e2e's cyclone \
                   pubsub cases run the C examples (c_talker/c_listener). The Rust \
                   cyclone talker/listener fixtures are built, so the lane is \
                   affordable — file one if wanted.")),
       LinuxFixtures, RosEdition(Cyclonedds), NanoToRos, NO_TEST),
    ic("native-service-rust-cyclone-r2n-CARVED",
       c(Linux, Rust, Cyclonedds, Service, Interop,
         CarveOut("no Rust/Cyclonedds service-interop lane; interop_e2e's cyclone \
                   service case runs the C example (c_service_server). The Rust \
                   cyclone service-server/client fixtures are built, so the lane is \
                   affordable — file one if wanted.")),
       LinuxFixtures, RosEdition(Cyclonedds), BiDir, NO_TEST),

    // ── phase-381 — READ the graph a stock ROS 2 node is in ──────────────
    // tests/graph_interop.rs. The only cell whose subject is DISCOVERY rather
    // than delivery, and the one that would have caught issue 0903: twelve
    // slots were produced, reachable from three languages, mutation-tested and
    // `check-api-parity`-clean while the feature did not work, because every
    // check tested our code against our own assumptions.
    ic("native-graph-rust-zenoh-r2n",
       c(Linux, Rust, Zenoh, Graph, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "graph_interop"),
    // Cyclone's half. `graph.cpp` PUBLISHED `ros_discovery_info` since
    // phase-177.36 and only gained a reader in W5, which has never been run
    // against a live participant.
    ic("native-graph-rust-cyclone-r2n",
       c(Linux, Rust, Cyclonedds, Graph, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), RosToNano, "graph_interop"),
    // Issue 2106 — XRCE's half: node names read from `ros_discovery_info`
    // through the Agent, the ONE graph read the protocol allows. Every other
    // read slot answers UNSUPPORTED, and the case asserts that too.
    ic("native-graph-rust-xrce-r2n",
       c(Linux, Rust, Xrce, Graph, Interop, Runtime),
       LinuxFixtures, XrceAgent, RosToNano, "xrce_ros2_interop"),

    // ── phase-467 Q4 — the `/rosout` bridge's live peer ──────────────────
    // tests/rosout_interop.rs, ledger row `c:logging_rosout_enabled`.
    //
    // `Workload::Logging` already exists in `matrix::CELLS` at this very
    // coordinate, as a WORKSPACE cell: four images that log and are checked
    // for what reached the CONSOLE. That is a different subject. This asks
    // whether a log call reaches an OPERATOR — the `/rosout` topic, which is
    // how `ros2 topic echo`, `rqt_console` and every launch-side aggregator
    // read a running robot, and on which a nano-ros node was silent.
    //
    // It cannot be a case of `native-pubsub-rust-zenoh-n2r`: that cell
    // publishes a struct the fixture author wrote, and the delivery it proves
    // says nothing about a sink installed in `nros_log`'s dispatch walk
    // publishing records the RUNTIME raised. One RMW, because nothing in the
    // bridge is backend-specific — it is one generated message type on one
    // publisher.
    ic("native-logging-rust-zenoh-n2r",
       c(Linux, Rust, Zenoh, Logging, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "rosout_interop"),
    // issue 1589 — the same question through the C and C++ surfaces. The
    // bridge is one encoder (`nros_node::rosout::pump_raw`) under all three,
    // so what these add is the SURFACE: a C/C++ program creating the publisher
    // by name, declaring the capability, and pumping through its own handle.
    ic("native-logging-c-zenoh-n2r",
       c(Linux, C, Zenoh, Logging, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "rosout_interop"),
    ic("native-logging-cpp-zenoh-n2r",
       c(Linux, Cpp, Zenoh, Logging, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "rosout_interop"),

    // ── phase-433 W6 — the ACTIONS family's live peer ────────────────────
    // tests/ros2_action_e2e.rs. Until this row the family had NO interop cell
    // at all: every action row in `matrix::CELLS` is nano-to-nano, and both
    // ends of such a pair share whatever convention `service.cpp`'s five CDR
    // adapters implement, so the one property the adapters exist to provide is
    // the one property those rows cannot observe (issue 0976). Actions are also
    // the family with the widest unexplained runtime spread — issue 0902
    // measured goals completing 20–90 % of the time on one build — which is a
    // shape only a live peer surfaces.
    //
    // BOTH directions, one coordinate. The adapters sit on both sides of the
    // service path: `strip_goal_id_len_at` / `strip_nested_cdr_at` fire only
    // when nano-ros WRITES a SendGoal/GetResult request, so the R2N cell (a
    // stock `ros2 action send_goal` into the nano server) does not reach them
    // and the N2R cell (the nano client into a stock server) is where they run.
    // `coords_for` collapses direction, so `assert_test_bound` in that file
    // names the coordinate once.
    ic("native-action-rust-cyclone-r2n",
       c(Linux, Rust, Cyclonedds, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), RosToNano, "ros2_action_e2e"),
    ic("native-action-rust-cyclone-n2r",
       c(Linux, Rust, Cyclonedds, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), NanoToRos, "ros2_action_e2e"),

    // ── phase-455 W3 — the SAME two directions over zenoh ────────────────
    // The rows above are the whole of the ACTIONS family's live-peer
    // coverage and both are Cyclone, so the backend phase-455 is about —
    // zenoh-pico, whose `ZPICO_MAX_PENDING_REPLIES` reply-slot table is the
    // bounded resource issue 0902 exhausted — had never met a stock ROS 2
    // peer on the action path at all. The only zenoh action coverage is
    // `ros_editions_e2e`, which is the docker EDITION axis and deliberately
    // outside this list (see the module header).
    //
    // Not a duplicate of the Cyclone pair: the two backends share none of
    // the code under test on this path. Cyclone's action wire goes through
    // `service.cpp`'s five CDR adapters; zenoh's goes through a queryable
    // per service, which is what makes a SendGoal, a GetResult and a
    // CancelGoal each consume one of the four reply slots — the resource
    // whose exhaustion has no observable today (phase-455 W1). A green on
    // one backend is no evidence about the other, the same argument
    // `native-graph-rust-{zenoh,cyclone}-r2n` already carries one workload
    // over.
    //
    // BOTH directions, ONE coordinate, exactly as above: `coords_for`
    // collapses direction, so `assert_test_bound` in `ros2_action_e2e.rs`
    // names `(Linux, Rust, Zenoh, Action)` once for the pair.
    ic("native-action-rust-zenoh-r2n",
       c(Linux, Rust, Zenoh, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_action_e2e"),
    ic("native-action-rust-zenoh-n2r",
       c(Linux, Rust, Zenoh, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "ros2_action_e2e"),

    // ── GitHub #6840 — the action RESULT LAYOUT, against a stock peer ────
    // tests/ros2_action_layout_e2e.rs. The rows above all carry
    // `example_interfaces/Fibonacci`, whose result (`int32[] sequence`) is
    // laid out identically whether the GetResult reply is ROS's ONE stream
    // `{int8 status; Result result}` or status + pad + a result serialized on
    // its own — so they passed while nano-ros wrote the second. These use the
    // stock `test_msgs/NestedMessage`, whose result's `float64`/`int64`/
    // `uint64` members move under XCDR1 (Humble) between the two layouts: a
    // wrong one decodes as wrong numbers on the peer.
    //
    // Same coordinates as the Fibonacci rows, a different binary: the subject
    // is the layout, not the action plumbing, and a red here must not read as
    // evidence about those cells (or theirs about these). Both directions per
    // backend — the server's encode and the client's decode are separate code.
    ic("native-action-layout-rust-cyclone-r2n",
       c(Linux, Rust, Cyclonedds, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), RosToNano, "ros2_action_layout_e2e"),
    ic("native-action-layout-rust-cyclone-n2r",
       c(Linux, Rust, Cyclonedds, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), NanoToRos, "ros2_action_layout_e2e"),
    ic("native-action-layout-rust-zenoh-r2n",
       c(Linux, Rust, Zenoh, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_action_layout_e2e"),
    ic("native-action-layout-rust-zenoh-n2r",
       c(Linux, Rust, Zenoh, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "ros2_action_layout_e2e"),

    // ── Native nano XRCE ↔ Agent ↔ fastrtps ─────────────────────────────
    // tests/xrce_ros2_interop.rs.
    ic("native-pubsub-rust-xrce-n2r",
       c(Linux, Rust, Xrce, Pubsub, Interop, Runtime),
       LinuxFixtures, XrceAgent, NanoToRos, "xrce_ros2_interop"),
    ic("native-service-rust-xrce-r2n",
       c(Linux, Rust, Xrce, Service, Interop, Runtime),
       LinuxFixtures, XrceAgent, BiDir, "xrce_ros2_interop"),

    // ── Native nano lifecycle ↔ `ros2 lifecycle` ────────────────────────
    ic("native-lifecycle-rust-zenoh",
       c(Linux, Rust, Zenoh, Lifecycle, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "interop_e2e"),
    // tests/c_lifecycle_interop.rs — issue 2828: a C node bound with
    // `rclc_executor_node_init`, its REP-2002 services registered through the
    // executor-level call, driven by stock `ros2 lifecycle` through the cycle.
    // Its services must be the node's own (`/c_lifecycle_node/...`), not
    // `//get_state` (issue 2429).
    ic("native-lifecycle-c-zenoh",
       c(Linux, C, Zenoh, Lifecycle, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "c_lifecycle_interop"),
    // tests/lifecycle_pair_interop.rs -- phase-554 W9: two managed nodes in one
    // image, driven one at a time by stock `ros2 lifecycle`. Each keeps its own
    // state, and each node's publisher is silent until that node is active,
    // stops at deactivate and resumes at the next activate. A publish from
    // `on_activate` goes out.
    ic("native-lifecycle-pair-c-zenoh",
       c(Linux, C, Zenoh, Lifecycle, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "lifecycle_pair_interop"),
    ic("native-lifecycle-pair-cpp-zenoh",
       c(Linux, Cpp, Zenoh, Lifecycle, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "lifecycle_pair_interop"),
    // The same pair on the two DDS-shaped backends, where each managed node
    // pays its own service entities.
    ic("native-lifecycle-pair-c-cyclonedds",
       c(Linux, C, Cyclonedds, Lifecycle, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), BiDir, "lifecycle_pair_interop"),
    ic("native-lifecycle-pair-cpp-cyclonedds",
       c(Linux, Cpp, Cyclonedds, Lifecycle, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), BiDir, "lifecycle_pair_interop"),
    ic("native-lifecycle-pair-c-xrce",
       c(Linux, C, Xrce, Lifecycle, Interop, Runtime),
       LinuxFixtures, XrceAgent, BiDir, "lifecycle_pair_interop"),
    ic("native-lifecycle-pair-cpp-xrce",
       c(Linux, Cpp, Xrce, Lifecycle, Interop, Runtime),
       LinuxFixtures, XrceAgent, BiDir, "lifecycle_pair_interop"),

    // ── Zephyr native_sim QoS interop ───────────────────────────────────
    // phase-441 W5 — this header read "Zephyr on-target QoS interop", which
    // claimed what the coordinate does not support: `ZephyrNativeSim` is
    // `native_sim/native/64`, where the sockets are OFFLOADED to the host and
    // the pointer width is the host's, so no RTOS network stack is in the path.
    // The cell is real coverage (it caught issue 0141) and it is not a witness
    // for a device. `ZephyrQemuCortexM` is the coordinate that would be.
    // Issue 0341 — the ONLY runtime test of this shape
    // (qos_zephyr_ros2_interop_e2e.rs) boots the RUST `ws-qos-rust` zephyr entry
    // over zenoh-pico → rmw_zenoh_cpp. The matrix used to declare Cpp/Cyclonedds,
    // which nothing ran (defect 2). Model reality here; carve the never-run shape.
    ic("zephyr-qos-rust-zenoh",
       c(ZephyrNativeSim, Rust, Zenoh, Qos, Interop, Runtime),
       ZephyrWestLeaves, RosEdition(Zenoh), BiDir, "qos_zephyr_ros2_interop_e2e"),
    ic("zephyr-qos-cpp-cyclone-CARVED",
       c(ZephyrNativeSim, Cpp, Cyclonedds, Qos, Interop,
         CarveOut("no zephyr Cpp/Cyclonedds QoS-interop lane; the QoS zephyr \
                   interop test runs Rust/Zenoh (zenoh-pico). File a lane if wanted.")),
       ZephyrWestLeaves, RosEdition(Cyclonedds), BiDir, NO_TEST),

    // ── phase-441 W1 — the live peer, one BOARD over ─────────────────────
    // The row above is `ZephyrNativeSim`, i.e. `native_sim/native/64`:
    // `CONFIG_NET_SOCKETS_OFFLOAD=y`, so its sockets, its libc and its 64-bit
    // pointers are the HOST's and no RTOS network stack is ever in the path.
    // Until this row, that was the whole of our non-Linux live-peer coverage —
    // one platform, one language, one RMW, one workload — and calling it
    // "on-target" was doing work the artifact did not support.
    //
    // This cell is `mps2_an385`: a 32-bit Cortex-M3 running Zephyr's IN-KERNEL
    // IP stack over `eth_smsc911x`, reaching a host router through QEMU SLIRP.
    // Everything else is deliberately held still — same RMW (zenoh-pico), same
    // peer, same direction, same crossing mechanism (a baked TCP locator, not
    // multicast: SLIRP is unicast-only and TAP needs root).
    //
    // Two axes move rather than one, and the second is forced. The workload is
    // `Pubsub`, not the sibling's `Qos`, because no QoS workspace entry exists
    // for any board but native_sim in ANY language — a QoS cell here would mean
    // authoring an entry, a `[[workspace_fixture]]` row, a west build name and
    // a port bake, none of which is the axis W1 exists to move. The C talker
    // leaf is already built by the west lane at exactly this coordinate
    // (`build-cortex-m-c-talker-zenoh`, locator `tcp/10.0.2.2:10700`), so this
    // row adds a live peer and nothing else.
    //
    // The language is C, and NOT for the reason phase-441 gives: issue 0432
    // (`zephyr-lang-rust` cannot build for a board with gpio nodes) was
    // RESOLVED 2026-08-12 by phase-346 W2/W3 and the Rust leaf has run since.
    // C is what the existing lane-built leaf is; it also exercises the other
    // half of our API surface from the Rust sibling above.
    ic("zephyr-cortex-m-pubsub-c-zenoh",
       c(ZephyrQemuCortexM, C, Zenoh, Pubsub, Interop, Runtime),
       ZephyrWestLeaves, RosEdition(Zenoh), NanoToRos,
       "pubsub_zephyr_cortex_m_ros2_interop_e2e"),

    // ── phase-441 W3 — the SECOND KERNEL's live peer ────────────────────
    // tests/pubsub_freertos_ros2_interop_e2e.rs. Every other on-target row in
    // this list is Zephyr native_sim, whose sockets, pointer width and libc are
    // the HOST's (`matrix.rs`: "Zephyr native_sim (NSOS host sockets)"). So
    // before this row the live-peer coverage of the RTOS ports was one kernel,
    // one board, and a network stack that is not an RTOS network stack.
    //
    // This one is a different kernel (FreeRTOS), a different IP stack (lwIP
    // over the emulated LAN9118), a 32-bit target (thumbv7m), a different libc
    // (newlib-nano) and a real emulator — and it reaches the host over QEMU
    // SLIRP, unicast only, which is what makes it affordable: CLAUDE.md forbids
    // `sudo`, TAP needs `ip tuntap add`, and zenoh-pico's baked
    // `tcp/10.0.2.2:<port>` locator needs no multicast at all. (Cyclone's SPDP
    // does; that is issue 1251 and phase-441 W2's measurement, deliberately not
    // this cell's problem.)
    //
    // C rather than Rust, and that is a second axis moved for free: the
    // existing on-target row runs the Rust API, this one runs the C ABI
    // (`nros_cpp_publisher_create` out of `examples/workspaces/c`) — the half
    // of the surface an RTOS consumer is most likely to be using.
    //
    // It reuses `entry_e2e`'s freertos_c image and therefore its baked router
    // port (`port_of(FreertosMps2, C, EntryPubsub)`), exactly as the zephyr QoS
    // interop cell reuses the `ws-qos-rust` image and port. Two binaries on one
    // port must not run at once, so `.config/nextest.toml` puts this one in
    // `matrix-consumers-serial` with `entry_e2e` — and the override has to sit
    // ABOVE `binary(~freertos)`, or `qemu-emulated` claims it first and the
    // serialization silently does not happen (the phase-373 W1 defect, one
    // binary over).
    ic("freertos-mps2-pubsub-c-zenoh-n2r",
       c(FreertosMps2, C, Zenoh, EntryPubsub, Interop, Runtime),
       FreertosMps2Fixtures, RosEdition(Zenoh), NanoToRos,
       "pubsub_freertos_ros2_interop_e2e"),

    // ── phase-441 W6 — the first CYCLONE RTOS image to meet a stock peer ──
    // Every board cell above is zenoh, which crosses slirp by dialling a TCP
    // router. Cyclone discovers by SPDP, which slirp cannot carry, so this
    // cell is W2's measured recipe on a real image: the mps3-an536 FreeRTOS
    // C++ talker (`slirp_bringup`, whose baked `rmw/cyclonedds.xml` is the
    // guest half of `dds_isolation::CycloneSlirpPair`), QEMU forwarding its
    // two unicast ports, and `rmw_cyclonedds_cpp` on the host with the pair's
    // host half. Held for a minute, not to the first sample: the island image
    // issue 0997 was found on announced SPDP once and lost every peer's lease
    // about 10 s later, which a first-sample cell would pass.
    ic("freertos-an536-pubsub-cpp-cyclone-n2r",
       c(FreertosMps2, Cpp, Cyclonedds, EntryPubsub, Interop, Runtime),
       FreertosMps2Fixtures, RosEdition(Cyclonedds), NanoToRos,
       "pubsub_freertos_an536_cyclone_ros2_interop_e2e"),
    // The same image's fragmented leg (issue 0917), turned around: the
    // bringup's second image is a LISTENER and a host rclpy node publishes an
    // 8-fragment `std_msgs/String`, because the island's defect was on
    // RECEIVE. Its own cell, not a case of the one above, so a green on
    // either is no evidence about the other — the CASE_CELLS map splits them.
    ic("freertos-an536-pubsub-cpp-cyclone-r2n",
       c(FreertosMps2, Cpp, Cyclonedds, EntryPubsub, Interop, Runtime),
       FreertosMps2Fixtures, RosEdition(Cyclonedds), RosToNano,
       "pubsub_freertos_an536_cyclone_ros2_interop_e2e"),

    // GitHub #7143 -- a stock rclpy publisher bursts at the mps3-an536 Rust
    // zenoh listener while every host CPU is busy; each cycle's steady phase
    // must still reach it. With the router's default 1 ms drop deadline the
    // router stopped writing to the guest's session for good after a burst.
    ic("freertos-an536-pubsub-rust-zenoh-r2n-burst-load",
       c(FreertosMps2, Rust, Zenoh, EntryPubsub, Interop, Runtime),
       FreertosMps2Fixtures, RosEdition(Zenoh), RosToNano,
       "pubsub_freertos_an536_zenoh_burst_load_e2e"),

    // phase-511 C — issue 1251's profile pair, measured through libslirp
    // itself: the Cyclone backend's C++ `ros2_pub` runs as a guest inside a
    // user + network namespace whose only way out is `slirp4netns`, and a
    // stock `ros2 topic echo` on the host receives it. The nano side is the
    // `cyclone_slirp_guest` compile-check row, which every fixture lane builds.
    ic("native-slirp-pubsub-cpp-cyclone-n2r",
       c(Linux, Cpp, Cyclonedds, Pubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), NanoToRos,
       "cyclone_slirp_pair"),

    // ── Declarative cross-RMW bridges ───────────────────────────────────
    // The nano bridge is a `ws-bridge-*-rust` linux_entry; a ROS 2 peer sits on
    // the egress side. cell.rmw = the INGRESS the nano side dials.
    ic("bridge-zenoh-to-cyclone",
       c(Linux, Rust, Zenoh, Pubsub, Bridge, Runtime),
       LinuxFixtures, NanoBridge { ingress: Zenoh, egress: Cyclonedds }, NanoToRos,
       "declarative_bridge_zenoh_to_cyclonedds"),
    ic("bridge-zenoh-to-xrce",
       c(Linux, Rust, Zenoh, Pubsub, Bridge, Runtime),
       LinuxFixtures, NanoBridge { ingress: Zenoh, egress: Xrce }, NanoToRos,
       "declarative_bridge_zenoh_to_xrce"),

    // ── Imperative (issue 0053) zenoh→cyclone bridge — the G4 blind spot the
    //    binding closes (phase-329 W3). Same coordinate as the declarative
    //    sibling, distinct test. ──────────────────────────────────────────
    ic("bridge-zenoh-to-cyclone-imperative",
       c(Linux, Rust, Zenoh, Pubsub, Bridge, Runtime),
       LinuxFixtures, NanoBridge { ingress: Zenoh, egress: Cyclonedds }, NanoToRos,
       "bridge_zenoh_to_cyclonedds"),

    // ── Native nano ↔ stock ROS 2, the previously-unbound live-peer lanes
    //    (phase-329 W3). Each file mixes host-only cases with a ROS-2-facing
    //    lane; the coordinate below is the interop lane's. ─────────────────
    // tests/qos_override_e2e.rs — a plan QoS override reaches the ADVERTISED
    // profile a stock rmw_zenoh_cpp peer reads (issue 0052/0303/0306).
    ic("native-qos-override-rust-zenoh",
       c(Linux, Rust, Zenoh, Qos, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "qos_override_e2e"),
    // tests/params.rs — `ros2 param list/get/set` against a nano params entry.
    ic("native-params-rust-zenoh",
       c(Linux, Rust, Zenoh, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "params"),
    // tests/params_per_node_interop.rs — phase-426 W6, the cell that would have
    // caught three parameter stores coexisting. Same coordinate as its sibling
    // above and a DIFFERENT test, the shape `bridge-zenoh-to-cyclone{,-imperative}`
    // already has: the coordinate says what is built, not what is asked of it.
    // Its sibling drives one node, and one node is precisely what the phase-426
    // defect is invisible through — the six services were published under the
    // EXECUTOR's identity, so a single-node image reads the same before and
    // after. This one runs `ros2 param list/get/set` against a TWO-node image
    // and asserts each node's own FQN answers with its own value.
    ic("native-params-per-node-rust-zenoh",
       c(Linux, Rust, Zenoh, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "params_per_node_interop"),
    // tests/ros2_cli_parity_interop.rs — phase-556, the ROS 2 interface
    // compatibility audit: the same `ros2` CLI question asked of a nano-ros
    // node and of a stock node declaring the same interface, each alone on its
    // own router, and the answers compared (`nros_tests::ros2_compat`). One
    // cell per workload the audit asks about; same coordinates as the cells
    // above and below, different tests — the coordinate says what is built,
    // not what is asked of it.
    ic("native-ros2-cli-parity-params-rust-zenoh",
       c(Linux, Rust, Zenoh, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    ic("native-ros2-cli-parity-service-rust-zenoh",
       c(Linux, Rust, Zenoh, Service, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    ic("native-ros2-cli-parity-action-rust-zenoh",
       c(Linux, Rust, Zenoh, Action, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    ic("native-ros2-cli-parity-pubsub-rust-zenoh",
       c(Linux, Rust, Zenoh, Pubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    // phase-556 W6 — the QoS `ros2 topic info -v` reports for an endpoint with
    // every policy off its default (`qos-override-pubsub`, `graph-profile`).
    ic("native-ros2-cli-parity-qos-rust-zenoh",
       c(Linux, Rust, Zenoh, Qos, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    // phase-556 W2 — `ros2 param` against the C and C++ parameter examples
    // (`c-parameters`, `cpp-parameters`), each compared with an rclpy node
    // declaring what the example holds.
    // tests/ros2_cli_parity_dds_interop.rs — phase-556 W16 and W17: the same
    // W2 to W6 queries on the two DDS backends, whose answers come from code of
    // their own (Cyclone's `graph.cpp` and `topic_prefix.hpp`, XRCE's `graph.c`
    // and the Agent's entities). One cell per backend: each case runs once per
    // backend, as an rstest case named for it, mapped below.
    ic("native-ros2-cli-parity-graph-rust-cyclonedds",
       c(Linux, Rust, Cyclonedds, Graph, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), RosToNano, "ros2_cli_parity_dds_interop"),
    ic("native-ros2-cli-parity-graph-rust-xrce",
       c(Linux, Rust, Xrce, Graph, Interop, Runtime),
       LinuxFixtures, XrceAgent, RosToNano, "ros2_cli_parity_dds_interop"),
    ic("native-ros2-cli-parity-params-c-zenoh",
       c(Linux, C, Zenoh, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    ic("native-ros2-cli-parity-params-cpp-zenoh",
       c(Linux, Cpp, Zenoh, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "ros2_cli_parity_interop"),
    // tests/c_param_server_interop.rs — phase-491 W6 (RFC-0105 §Interop
    // proof): a C node built only on rclc's parameter-server API, driven by
    // stock `ros2 param` — the callback's veto, the remotely enforced range,
    // read-only, and a set that reads back.
    ic("native-params-c-zenoh",
       c(Linux, C, Zenoh, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "c_param_server_interop"),
    // Issue 1268 — the SAME test against the SAME image on Cyclone (row
    // `param-two-node-talker-cyclone`). Cyclone creates a service only if its
    // request and reply types have a registered descriptor, and nothing
    // registered `rcl_interfaces`: every parameter service failed to create with
    // UNSUPPORTED while this cell's zenoh sibling stayed green, so a green zenoh
    // case says nothing about it — the reason issue 1269 gave for
    // `native-multinode-rust-cyclone` two entries down, and the same shape.
    ic("native-params-per-node-rust-cyclone",
       c(Linux, Rust, Cyclonedds, Params, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), BiDir, "params_per_node_interop"),
    // Issue 1722 — XRCE. Its service request buffer was not sized from the
    // declared parameters: a stock 25-name `set_parameters` (~2.4 KB) was
    // dropped by the 1,024-byte default. The fixture declares those 25.
    ic("native-params-25-rust-xrce",
       c(Linux, Rust, Xrce, Params, Interop, Runtime),
       LinuxFixtures, XrceAgent, RosToNano, "params_per_node_interop"),
    // tests/rust_multi_node_per_node_graph.rs — a multi-node Rust entry shows
    // one graph node per launch component in `ros2 node list` (#104/phase-268).
    ic("native-multinode-rust-zenoh",
       c(Linux, Rust, Zenoh, EntryPubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "rust_multi_node_per_node_graph"),
    // Issue 1269 — the SAME image on Cyclone (`[image.linux_cyclonedds]`,
    // row `workspace-rust-native-cyclonedds`), asserting the SAME node set.
    // Cyclone announces nodes through `ros_discovery_info`, not liveliness
    // tokens, and published one session-named node for the whole image until
    // 1269 — so a green zenoh case says nothing about it.
    ic("native-multinode-rust-cyclone",
       c(Linux, Rust, Cyclonedds, EntryPubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), NanoToRos, "rust_multi_node_per_node_graph"),
    // Issue 1292 — and XRCE's third. The client writes `ros_discovery_info`
    // through the Agent, with GIDs it learns (participant prefix, by a
    // self-addressed request) and predicts (endpoint keys, from the Agent's
    // numbering), so this cell asks `ros2 node info` as well as `node list`.
    ic("native-multinode-rust-xrce",
       c(Linux, Rust, Xrce, EntryPubsub, Interop, Runtime),
       LinuxFixtures, XrceAgent, NanoToRos, "rust_multi_node_per_node_graph"),
    // tests/cpp_multi_node_entry.rs — the C++ typed multi-node entry's pubsub +
    // per-node graph visibility against a stock ROS 2 peer (phase-257/268).
    ic("native-multinode-cpp-zenoh",
       c(Linux, Cpp, Zenoh, EntryPubsub, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), NanoToRos, "cpp_multi_node_entry"),

    // ── phase-433 W6 (jobs 3–5) — what we ADVERTISE about ourselves ──────
    // tests/advertised_state_interop.rs. Matched counts, the publisher GID,
    // the actual-QoS read-back (issue 0823) and `get_serialization_format`:
    // six slots that are `produced` and had never met a peer. The same trap
    // phase-381 walked into — produced, mutation-tested, parity-clean, and the
    // feature did not work (issue 0903).
    //
    // Cyclonedds is not a choice. It is the only backend that fills any of
    // them: zenoh reaches the vtable through `RustBackendAdapter::VTABLE`,
    // which ends `..EMPTY_VTABLE`, and the XRCE / uORB initialisers stop
    // before them. There is no zenoh sibling to carve, because there is no
    // zenoh implementation to run.
    //
    // BiDir: the publisher half needs a peer that SUBSCRIBES (to move
    // `publisher_count_matched_subscriptions`) and the subscription half needs
    // one that PUBLISHES, on separate topics — a writer and a reader on one
    // topic in one participant match EACH OTHER, which would make the rise
    // from zero unobservable.
    ic("native-advertised-state-rust-cyclone-bidir",
       c(Linux, Rust, Cyclonedds, AdvertisedState, Interop, Runtime),
       LinuxFixtures, RosEdition(Cyclonedds), BiDir, "advertised_state_interop"),

    // ── phase-433 W6 — a QoS STATUS EVENT fires against a live peer ──────
    // tests/qos_event_interop.rs. The four event slots (`publisher_event_init`,
    // `publisher_take_event`, `subscription_event_init`,
    // `subscription_take_event`) are `produced` and had never met a peer.
    //
    // They are the family least able to be tested in isolation: a QoS event's
    // input is a REMOTE entity's state. Four of the five kinds our ABI defines
    // are, in the zenoh shim, comparisons of our own clock against our own
    // timestamps — `LivelinessLost` and `OfferedDeadlineMissed` on the publisher
    // are literally self-observations. `LivelinessChanged` is the one whose
    // trigger is another process: the set of publishers holding an `@ros2_lv`
    // token matching the topic. That makes it the only INTEROP claim in the
    // family, because the token is written by `rmw_zenoh_cpp` and matched by our
    // wildcard, and the tree's only existing check of that wildcard matches it
    // against a keyexpr OUR OWN builder produced.
    //
    // Note what our ABI does NOT have: an incompatible-QoS kind. Upstream's
    // `RMW_EVENT_OFFERED_QOS_INCOMPATIBLE` / REQUESTED_QOS_INCOMPATIBLE have no
    // counterpart in `rmw_event_type_t`, so the cheapest event to provoke from a
    // stock peer is not one we can represent.
    ic("native-qos-event-rust-zenoh-r2n",
       c(Linux, Rust, Zenoh, QosEvents, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), RosToNano, "qos_event_interop"),
    // Issue 2039 — the same family through the C API. The Rust cell above
    // reaches the backend through `nros-node`; a C application goes through
    // nros-c's process-wide `status_event_slots` table and the
    // generation-tagged slot reference between the backend and the user's
    // callback, which no live foreign peer had met. The probe
    // (`bins/matched-events-probe-c`) registers the publisher + subscription
    // MATCHED callbacks and `LivelinessChanged`; a stock `ros2 topic echo`
    // matches its publisher and a stock `ros2 topic pub` its subscription, so
    // both directions are exercised — BiDir — and the counts must rise when
    // the peers start and fall when they stop. Zenoh only: Cyclone delivers no
    // status event to an application (issue 1164, the carve-out below).
    ic("native-qos-event-c-zenoh-bidir",
       c(Linux, C, Zenoh, QosEvents, Interop, Runtime),
       LinuxFixtures, RosEdition(Zenoh), BiDir, "qos_event_interop"),
    // Cyclone's half, carved rather than run — and the carve-out IS the W6
    // finding for that backend, measured from `vtable.cpp` rather than assumed.
    //
    // `subscription_event_init` and `publisher_event_init` are NULL there
    // (`kRegisterSubscriptionEvent` / `kRegisterPublisherEvent`, "deferred"
    // since phase 108). The other two slots, `subscription_take_event` and
    // `publisher_take_event`, ARE implemented and read real
    // `dds_get_*_status` counters — but nothing calls them: the Rust adapter
    // sets both to `None`, `nros-node` exposes no poll API, and a repo-wide
    // grep for `take_event` finds no consumer outside cyclonedds' own
    // `tests/status_events.cpp`. So a Cyclone application cannot observe a
    // status event by either half of the surface, and a live peer cannot change
    // that; the missing piece is a runtime poll path, not a lane.
    ic("native-qos-event-rust-cyclone-r2n-CARVED",
       c(Linux, Rust, Cyclonedds, QosEvents, Interop,
         CarveOut("cyclonedds cannot deliver a QoS status event to an application \
                   at all: both `*_event_init` slots are NULL, and the \
                   `*_take_event` pair it does implement has no caller in the \
                   tree outside its own C++ unit test. A live peer would change \
                   nothing — the gap is a runtime poll path. Issue 1164.")),
       LinuxFixtures, RosEdition(Cyclonedds), RosToNano, NO_TEST),
];

/// `cell` sentinel for a case that is evidence for NO interop cell.
pub const NO_CELL: &str = "(no cell — evidence for none)";

/// One CASE of a shared interop binary and the cell it is evidence FOR —
/// issue 1191.
///
/// Several binaries host more than one Runtime cell, and those are the ones
/// [`CASE_CELLS`] must map: `interop_e2e`, `graph_interop`,
/// `rust_multi_node_per_node_graph`, `ros2_action_e2e` (four cells since
/// phase-455 W3 added the zenoh pair) and `xrce_ros2_interop`. A TOTAL is not
/// written here on purpose — this sentence carried "eleven binaries host the
/// nineteen Runtime cells" while the list held 27, which is what a hand-kept
/// count does. The mapping itself is gated from both ends, below.
///
/// Until this table existed, the verdict ledger
/// (`scripts/check-interop-verdicts.py`) attributed a junit case to the BINARY,
/// so every case of `interop_e2e` was evidence — and counter-evidence — for all
/// five of its cells at once: one failing case (issue 1190's
/// case_2_zenoh_pubsub_ros2_to_nano) refused a recording for the four cells
/// whose own cases had all passed.
///
/// A coordinate cannot do this job. `native-action-rust-cyclone-{r2n,n2r}` are
/// ONE `(Linux, Rust, Cyclonedds, Action)` coordinate in ONE binary and differ
/// only by direction, which [`coords_for`] collapses on purpose. Nor may a case
/// be matched to a cell by NAME: a cell id and a case name are different
/// vocabularies, and a substring rule reads as working until a rename.
///
/// So the assignment is WRITTEN DOWN here, and gated from both ends:
///
/// * Rust (below): every `cell` is a real `Tier::Runtime` cell of that same
///   binary, no `(test, case)` pair is claimed twice, and every cell of a
///   shared binary owns at least one case — a cell owning none could never be
///   recorded again.
/// * Python (`check-interop-verdicts.py`): the case names here are exactly the
///   cases the binary's source actually runs — derived from `#[test]` /
///   `#[rstest]` and rstest's own `case_<n>_<description>` naming — so a
///   renamed, added or deleted case turns the gate RED instead of silently
///   dropping or inventing evidence. A junit that carries a case this table
///   does not name is REFUSED at `--record` time for the same reason.
///
/// `case` is spelled AS THE JUNIT SPELLS IT: `<fn>` for a plain `#[test]`, and
/// `<fn>::case_<n>_<description>` for an rstest `#[case::<description>(…)]`
/// (`n` left-zero-padded to the width of the case count, which is rstest's
/// rule, not ours).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CaseOwner {
    /// The test binary — an `ic(...)` row's `test`.
    pub test: &'static str,
    /// The case, as the junit spells it.
    pub case: &'static str,
    /// The [`CELLS`] id this case is evidence for, or [`NO_CELL`].
    pub cell: &'static str,
    /// Why no cell owns it. Non-empty exactly when `cell` is [`NO_CELL`] — an
    /// unowned case is a DECISION (a lane that does not exist), not an
    /// omission, and it stops being evidence for anybody.
    pub reason: &'static str,
}

const fn co(test: &'static str, case: &'static str, cell: &'static str) -> CaseOwner {
    CaseOwner {
        test,
        case,
        cell,
        reason: "",
    }
}

const fn unowned(test: &'static str, case: &'static str, reason: &'static str) -> CaseOwner {
    CaseOwner {
        test,
        case,
        cell: NO_CELL,
        reason,
    }
}

/// The case → cell map for every binary that hosts more than one Runtime cell.
///
/// A binary listed here is mapped EXHAUSTIVELY: the Python gate requires its
/// rows to cover exactly the cases the source runs (binding tests excluded —
/// they are evidence of nothing). A binary with a single Runtime cell needs no
/// rows: its every case is that cell's, which is what the ledger already
/// assumed. Such a binary gaining a second cell turns the gate red, which is
/// the moment the map becomes necessary.
#[rustfmt::skip]
pub const CASE_CELLS: &[CaseOwner] = &[
    // ── interop_e2e — six cells, thirteen cases ───────────────────────────
    // Each row is `scenario_coord()`'s answer for that case's `Scenario`
    // (tests/interop_e2e.rs), and those five coordinates are distinct, so the
    // assignment is the one the per-case tripwire already asserts — written
    // where a tool without a compiler can read it. Direction does NOT split a
    // cell: case_02/case_03/case_10 run ROS-2-to-nano against the cell whose id ends
    // `-n2r`, exactly as `coords_for` collapses the two.
    co("interop_e2e", "interop::case_01_zenoh_pubsub_nano_to_ros2",      "native-pubsub-rust-zenoh-n2r"),
    co("interop_e2e", "interop::case_02_zenoh_pubsub_ros2_to_nano",      "native-pubsub-rust-zenoh-n2r"),
    co("interop_e2e", "interop::case_03_zenoh_pubsub_stock_demo_nodes_cpp", "native-pubsub-rust-zenoh-n2r"),
    co("interop_e2e", "interop::case_04_zenoh_service_nano_server",      "native-service-rust-zenoh-r2n"),
    co("interop_e2e", "interop::case_05_zenoh_service_ros2_server",      "native-service-rust-zenoh-r2n"),
    co("interop_e2e", "interop::case_06_cyclone_pubsub_nano_to_ros2",    "native-pubsub-c-cyclone-n2r"),
    co("interop_e2e", "interop::case_07_cyclone_pubsub_ros2_to_nano",    "native-pubsub-c-cyclone-n2r"),
    co("interop_e2e", "interop::case_08_cyclone_service_nano_server",    "native-service-c-cyclone-r2n"),
    co("interop_e2e", "interop::case_09_zenoh_lifecycle_full_cycle",     "native-lifecycle-rust-zenoh"),
    // phase-516 W1c — a ros2 flood through the router rule to the nano
    // listener: ROS-2-to-nano on the pubsub cell, like case_02.
    co("interop_e2e", "interop::case_10_zenoh_pubsub_router_downsampling", "native-pubsub-rust-zenoh-n2r"),
    // issue 2136 — a stock rmw_zenoh_cpp server answering the nano client,
    // which asserts each reply's `ServiceInfo` (`take_response_with_info`).
    co("interop_e2e", "interop::case_11_zenoh_service_response_info",     "native-service-rust-zenoh-r2n"),
    // issue 2148 — the same stock server answering the C++ client, which
    // reads each reply's request header (`PollClient::take_response`).
    co("interop_e2e", "interop::case_12_zenoh_service_response_header_cpp", "native-service-cpp-zenoh-n2r"),
    // issue 2163 — a stock latched publisher late-joined by the nano
    // constrained-link probe (graph discovery off / on, transient-local /
    // volatile): ROS-2-to-nano on the pubsub cell, like case_02.
    co("interop_e2e", "interop::case_13_zenoh_constrained_link_latched_late_join", "native-pubsub-rust-zenoh-n2r"),

    // ── pubsub_freertos_an536_cyclone_ros2_interop_e2e — phase-441 W6 ───
    // The talker cell and the fragmented-sample listener (issue 0917): one
    // coordinate, two directions, two questions. The bake check holds the
    // guest XML BOTH images carry; it is recorded with the talker cell, where
    // it was first.
    co("pubsub_freertos_an536_cyclone_ros2_interop_e2e",
       "nros_freertos_an536_cyclone_publisher_stays_reachable_from_ros2",
       "freertos-an536-pubsub-cpp-cyclone-n2r"),
    co("pubsub_freertos_an536_cyclone_ros2_interop_e2e",
       "the_bringup_bakes_the_pairs_guest_half",
       "freertos-an536-pubsub-cpp-cyclone-n2r"),
    co("pubsub_freertos_an536_cyclone_ros2_interop_e2e",
       "nros_freertos_an536_cyclone_listener_keeps_receiving_a_fragmented_sample",
       "freertos-an536-pubsub-cpp-cyclone-r2n"),
    co("pubsub_freertos_an536_cyclone_ros2_interop_e2e",
       "nros_freertos_an536_cyclone_listener_keeps_up_with_a_line_rate_burst",
       "freertos-an536-pubsub-cpp-cyclone-r2n"),

    // ── params_per_node_interop — issue 1268 gave it a second cell ──────
    // Three zenoh cases (issue 2023 added the `/parameter_events` one) and one Cyclone case. Before the Cyclone cell existed this
    // binary needed no rows (one cell owns every case); adding it is exactly the
    // moment issue 1191 says the map becomes necessary — otherwise the Cyclone
    // case would be counter-evidence for the zenoh cell and vice versa.
    co("params_per_node_interop", "ros2_param_cli_addresses_each_node_by_its_own_fqn", "native-params-per-node-rust-zenoh"),
    co("params_per_node_interop", "ros2_topic_echo_sees_each_nodes_parameter_events", "native-params-per-node-rust-zenoh"),
    co("params_per_node_interop", "ros2_param_set_refuses_undeclared_and_off_step",    "native-params-per-node-rust-zenoh"),
    co("params_per_node_interop", "ros2_param_list_and_dump_answer_every_name_past_64", "native-params-per-node-rust-zenoh"),
    co("params_per_node_interop", "ros2_param_cli_addresses_each_node_on_cyclonedds",  "native-params-per-node-rust-cyclone"),
    co("params_per_node_interop", "xrce_set_parameters_naming_25_declared_lands",      "native-params-25-rust-xrce"),

    // ── ros2_cli_parity_interop — phase-556, one cell per workload ───────
    // Each case builds its own pair; the pair's nano-ros fixture is the cell.
    co("ros2_cli_parity_interop", "declared_parameters_answer_ros2_param_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "first_node_serves_the_six_parameter_services_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop",
       "each_node_of_a_two_node_image_serves_the_parameter_services_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop",
       "each_node_of_a_two_node_image_publishes_parameter_events_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "use_sim_time_answers_ros2_param_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop",
       "get_parameters_reply_for_an_undeclared_name_answers_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop",
       "describe_parameters_reply_for_an_undeclared_name_answers_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop",
       "delete_of_a_statically_typed_parameter_is_refused_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "off_step_set_is_refused_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "service_list_with_types_answers_as_stock_does",
       "native-ros2-cli-parity-service-rust-zenoh"),
    co("ros2_cli_parity_interop", "action_list_and_info_answer_as_stock_does",
       "native-ros2-cli-parity-action-rust-zenoh"),
    co("ros2_cli_parity_interop", "hidden_action_services_and_topics_answer_as_stock_does",
       "native-ros2-cli-parity-action-rust-zenoh"),
    co("ros2_cli_parity_interop", "default_qos_of_a_published_topic_reads_as_stock_does",
       "native-ros2-cli-parity-pubsub-rust-zenoh"),
    // phase-556 W4 to W6.
    co("ros2_cli_parity_interop", "node_info_of_a_publisher_answers_as_stock_does",
       "native-ros2-cli-parity-pubsub-rust-zenoh"),
    co("ros2_cli_parity_interop", "node_info_of_a_subscriber_answers_as_stock_does",
       "native-ros2-cli-parity-pubsub-rust-zenoh"),
    co("ros2_cli_parity_interop", "node_info_of_a_service_server_answers_as_stock_does",
       "native-ros2-cli-parity-service-rust-zenoh"),
    co("ros2_cli_parity_interop", "node_info_of_a_service_client_answers_as_stock_does",
       "native-ros2-cli-parity-service-rust-zenoh"),
    co("ros2_cli_parity_interop", "node_info_of_an_action_server_answers_as_stock_does",
       "native-ros2-cli-parity-action-rust-zenoh"),
    co("ros2_cli_parity_interop", "node_info_of_an_action_client_answers_as_stock_does",
       "native-ros2-cli-parity-action-rust-zenoh"),
    co("ros2_cli_parity_interop", "default_node_interfaces_compared_with_stock",
       "native-ros2-cli-parity-pubsub-rust-zenoh"),
    co("ros2_cli_parity_interop", "topic_list_with_types_answers_as_stock_does",
       "native-ros2-cli-parity-pubsub-rust-zenoh"),
    co("ros2_cli_parity_interop", "default_qos_of_a_subscription_reads_as_stock_does",
       "native-ros2-cli-parity-pubsub-rust-zenoh"),
    co("ros2_cli_parity_interop", "non_default_qos_of_a_publisher_reads_as_stock_does",
       "native-ros2-cli-parity-qos-rust-zenoh"),
    co("ros2_cli_parity_interop", "non_default_qos_of_a_subscription_reads_as_stock_does",
       "native-ros2-cli-parity-qos-rust-zenoh"),
    // phase-556 W2 — refusals, /parameter_events, load, and the C and C++
    // parameter examples.
    co("ros2_cli_parity_interop", "set_of_an_undeclared_name_is_refused_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "set_of_the_wrong_type_is_refused_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "parameter_event_for_a_set_reads_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "param_load_answers_as_stock_does",
       "native-ros2-cli-parity-params-rust-zenoh"),
    co("ros2_cli_parity_interop", "c_parameters_answer_ros2_param_as_stock_does",
       "native-ros2-cli-parity-params-c-zenoh"),
    co("ros2_cli_parity_interop", "cpp_parameters_answer_ros2_param_as_stock_does",
       "native-ros2-cli-parity-params-cpp-zenoh"),
    // The read-only refusal, against rclcpp's (`turtlesim_node`): the C
    // example holds the read-only parameter.
    co("ros2_cli_parity_interop", "set_of_a_read_only_parameter_is_refused_as_stock_does",
       "native-ros2-cli-parity-params-c-zenoh"),

    // ── ros2_cli_parity_dds_interop — phase-556 W16 / W17 ──────────────
    // Every case runs once per backend; the backend is the cell.
    co("ros2_cli_parity_dds_interop", "declared_parameters_answer_ros2_param_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "declared_parameters_answer_ros2_param_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "first_node_serves_the_six_parameter_services_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "first_node_serves_the_six_parameter_services_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "each_node_of_a_two_node_image_serves_the_parameter_services_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "each_node_of_a_two_node_image_serves_the_parameter_services_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "each_node_of_a_two_node_image_publishes_parameter_events_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "each_node_of_a_two_node_image_publishes_parameter_events_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "use_sim_time_answers_ros2_param_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "use_sim_time_answers_ros2_param_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "replies_for_an_undeclared_name_answer_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "replies_for_an_undeclared_name_answer_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "refusals_answer_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "refusals_answer_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "param_load_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "param_load_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "service_list_with_types_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "service_list_with_types_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "action_names_and_types_answer_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "action_names_and_types_answer_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_publisher_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_publisher_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_subscriber_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_subscriber_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_service_server_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_service_server_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_service_client_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "node_info_of_a_service_client_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "node_info_of_an_action_server_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "node_info_of_an_action_server_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "node_info_of_an_action_client_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "node_info_of_an_action_client_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "default_node_interfaces_match_stock::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "default_node_interfaces_match_stock::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "topic_list_with_types_answers_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "topic_list_with_types_answers_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),
    co("ros2_cli_parity_dds_interop", "default_qos_reads_as_stock_does::case_1_cyclonedds",
       "native-ros2-cli-parity-graph-rust-cyclonedds"),
    co("ros2_cli_parity_dds_interop", "default_qos_reads_as_stock_does::case_2_xrce",
       "native-ros2-cli-parity-graph-rust-xrce"),

    // ── rosout_interop — issue 1589 gave it two more cells ──────────────
    // One case per language; each resolves its own probe (the Rust cargo
    // fixture, or the C / C++ cmake leaf), so a C failure is no evidence about
    // the Rust cell and vice versa.
    co("rosout_interop", "a_nano_ros_log_call_reaches_ros2_topic_echo_rosout", "native-logging-rust-zenoh-n2r"),
    co("rosout_interop", "a_c_log_call_reaches_ros2_topic_echo_rosout",        "native-logging-c-zenoh-n2r"),
    co("rosout_interop", "a_cpp_log_call_reaches_ros2_topic_echo_rosout",      "native-logging-cpp-zenoh-n2r"),

    // ── graph_interop — one case per RMW, and the RMW is in the body ────
    // (`require_ros2()` vs `require_ros2_cyclonedds()`), not only in the name.
    co("graph_interop", "nano_ros_enumerates_a_stock_ros2_node", "native-graph-rust-zenoh-r2n"),
    co("graph_interop", "cyclone_enumerates_a_stock_ros2_node",  "native-graph-rust-cyclone-r2n"),
    // phase-467 Row 8 — the CHANGE EDGE, one case per RMW, against the SAME
    // two cells. No new cell, and that is the honest reading of what a cell
    // is: (platform, language, RMW, workload) did not move — the question
    // did. A third row here whose six fields matched an existing one would be
    // an intent list that says the same thing twice, which is what makes
    // `CASE_CELLS` the right mechanism (issue 1191): the reading case and the
    // change case are recorded separately, so a green on one is not
    // counter-evidence or evidence for the other.
    co("graph_interop", "a_peer_leaving_fires_the_graph_change_guard",
       "native-graph-rust-zenoh-r2n"),
    co("graph_interop", "cyclone_a_peer_leaving_fires_the_graph_change_guard",
       "native-graph-rust-cyclone-r2n"),
    // Issue 1495 — the PUBLISHER GID, one case per RMW, same two cells: the
    // coordinate did not move, the question did. A gid is a graph identity —
    // what `ros2 topic info --verbose` prints for an endpoint — so the graph
    // cells are where it is asked.
    co("graph_interop", "zenoh_publisher_gid_is_the_one_a_stock_peer_reads_and_reports",
       "native-graph-rust-zenoh-r2n"),
    co("graph_interop", "cyclone_take_gid_is_the_publishers_graph_gid",
       "native-graph-rust-cyclone-r2n"),

    // ── rust_multi_node_per_node_graph — one image, one case per RMW ────
    // Issue 1269. Each case names its backend in the body (the fixture it
    // resolves and the `ros2` env it lists through), not only in the name.
    co("rust_multi_node_per_node_graph", "rust_multi_node_entry_per_node_graph_nodes",
       "native-multinode-rust-zenoh"),
    co("rust_multi_node_per_node_graph", "rust_multi_node_entry_per_node_graph_nodes_cyclonedds",
       "native-multinode-rust-cyclone"),
    co("rust_multi_node_per_node_graph", "rust_multi_node_entry_per_node_graph_nodes_xrce",
       "native-multinode-rust-xrce"),
    // Issue 1732 — the same image must LEAVE the graph when it ends.
    co("rust_multi_node_per_node_graph",
       "rust_multi_node_entry_leaves_the_graph_when_it_ends_xrce",
       "native-multinode-rust-xrce"),

    // ── ros2_action_e2e — TWO coordinates, two directions each ──────────
    // The pair no coordinate can separate: which side drives is the whole
    // difference between the two cells of a backend, and it is what each
    // case does. phase-455 W3 added the zenoh backend, so this binary now
    // hosts four Runtime cells and the map is what keeps a zenoh result
    // from being recorded as Cyclone evidence.
    //
    // The two Cyclone cases are NOT renamed to match the `_over_zenoh`
    // suffix, and that asymmetry is deliberate: `.config/interop-verdicts.toml`
    // cites them by name, and this file's own gate treats a cited case whose
    // `fn` no longer exists as INERT evidence that still reads as coverage
    // (the issue-0743 class). A cosmetic rename would silently retract two
    // recorded passes.
    co("ros2_action_e2e", "a_stock_ros2_client_drives_the_nano_ros_action_server",
       "native-action-rust-cyclone-r2n"),
    co("ros2_action_e2e", "the_nano_ros_action_client_drives_a_stock_ros2_server",
       "native-action-rust-cyclone-n2r"),
    co("ros2_action_e2e", "a_stock_ros2_client_drives_the_nano_ros_action_server_over_zenoh",
       "native-action-rust-zenoh-r2n"),
    co("ros2_action_e2e", "the_nano_ros_action_client_drives_a_stock_ros2_server_over_zenoh",
       "native-action-rust-zenoh-n2r"),
    // GitHub #6839 / #6840 — the same r2n cells, asked about a goal the
    // server never saw: rclpy must decode the one-stream default reply.
    co("ros2_action_e2e", "a_stock_client_asking_about_an_unknown_goal_gets_a_decodable_default",
       "native-action-rust-cyclone-r2n"),
    co("ros2_action_e2e",
       "a_stock_client_asking_about_an_unknown_goal_gets_a_decodable_default_over_zenoh",
       "native-action-rust-zenoh-r2n"),

    // ── ros2_action_layout_e2e — GitHub #6840, the same shape as above ──
    // Two coordinates, two directions each; direction is the whole difference
    // between a backend's two cells, so the map is what tells them apart.
    co("ros2_action_layout_e2e",
       "a_stock_client_decodes_a_nested_result_from_the_nano_ros_server",
       "native-action-layout-rust-cyclone-r2n"),
    co("ros2_action_layout_e2e",
       "the_nano_ros_client_decodes_a_nested_result_from_a_stock_server",
       "native-action-layout-rust-cyclone-n2r"),
    co("ros2_action_layout_e2e",
       "a_stock_client_decodes_a_nested_result_from_the_nano_ros_server_over_zenoh",
       "native-action-layout-rust-zenoh-r2n"),
    co("ros2_action_layout_e2e",
       "the_nano_ros_client_decodes_a_nested_result_from_a_stock_server_over_zenoh",
       "native-action-layout-rust-zenoh-n2r"),

    // ── qos_event_interop — issue 2039 gave it a second cell ────────────
    // One case per language; each spawns its own probe (the Rust cargo
    // fixture, or the C cmake leaf), so a C failure is no evidence about the
    // Rust cell and vice versa.
    co("qos_event_interop", "stock_ros2_publisher_raises_a_liveliness_event",
       "native-qos-event-rust-zenoh-r2n"),
    co("qos_event_interop", "c_matched_and_liveliness_callbacks_follow_stock_ros2_peers",
       "native-qos-event-c-zenoh-bidir"),

    // ── xrce_ros2_interop — pubsub, service, and three cases with no cell ─
    co("xrce_ros2_interop", "test_xrce_to_ros2_pubsub",      "native-pubsub-rust-xrce-n2r"),
    co("xrce_ros2_interop", "test_ros2_to_xrce_pubsub",      "native-pubsub-rust-xrce-n2r"),
    // Issue 2978 — the same pair, a stock publisher's sample over 64 KiB
    // between small ones: the agent drops it and the stream goes on.
    co("xrce_ros2_interop", "an_oversized_relayed_sample_is_dropped_and_the_stream_goes_on",
       "native-pubsub-rust-xrce-n2r"),
    // Issue 2110 — the stock peer reading our PUBLISHER's identity: same cell,
    // the question moved from "does the sample arrive" to "is it ours".
    co("xrce_ros2_interop", "test_xrce_publisher_gid_is_the_one_a_stock_graph_reports",
       "native-pubsub-rust-xrce-n2r"),
    co("xrce_ros2_interop", "test_xrce_service_ros2_client", "native-service-rust-xrce-r2n"),
    // Issue 2106 — the graph cell: node names from `ros_discovery_info`, and
    // the change edge, both against a stock fastrtps talker.
    co("xrce_ros2_interop", "xrce_enumerates_a_stock_ros2_node", "native-graph-rust-xrce-r2n"),
    co("xrce_ros2_interop", "xrce_a_peer_leaving_fires_the_graph_change_guard",
       "native-graph-rust-xrce-r2n"),
    co("xrce_ros2_interop", "test_ros2_service_xrce_client", "native-service-rust-xrce-r2n"),
    // issue 2088 — the same cell's server half, asserting the request id the
    // XRCE backend reports (issue 2081's `take_request_with_info`).
    co("xrce_ros2_interop", "test_xrce_service_reports_the_stock_clients_request_id",
       "native-service-rust-xrce-r2n"),
    // issue 2120 — the same server, asserting the QoS a stock peer discovers on
    // both of its endpoints.
    co("xrce_ros2_interop",
       "test_xrce_service_endpoints_hold_the_requested_qos::case_1_services_default",
       "native-service-rust-xrce-r2n"),
    co("xrce_ros2_interop",
       "test_xrce_service_endpoints_hold_the_requested_qos::case_2_best_effort",
       "native-service-rust-xrce-r2n"),
    // The file runs three ACTION cases and `interop::CELLS` declares no
    // Xrce/Action cell — `cases_bound_to_interop_cells` names Pubsub and
    // Service only, and a coordinate set cannot show what has no row. They ran
    // as the pubsub and service cells' evidence until this table said
    // otherwise. Recorded rather than assigned: the gap is a missing CELL, not
    // a missing case.
    unowned("xrce_ros2_interop", "test_xrce_action_ros2_client",
            "no Xrce/Action interop cell exists; the case runs, and nothing in \
             interop::CELLS claims its coordinate"),
    unowned("xrce_ros2_interop", "test_xrce_action_ros2_concurrent",
            "no Xrce/Action interop cell exists (the concurrent-goal variant of \
             the case above)"),
    unowned("xrce_ros2_interop", "test_ros2_action_xrce_client",
            "no Xrce/Action interop cell exists (the ROS-2-drives-nano direction \
             of the two above)"),
    // ── lifecycle_pair_interop -- two cells, one case each ─────────────────
    // phase-554 W9: the C and the C++ image are separate cases, so a red on
    // one says nothing about the other.
    co("lifecycle_pair_interop",
       "two_managed_nodes_are_silent_until_each_is_active::case_1_c",
       "native-lifecycle-pair-c-zenoh"),
    co("lifecycle_pair_interop",
       "two_managed_nodes_are_silent_until_each_is_active::case_2_cpp",
       "native-lifecycle-pair-cpp-zenoh"),
    co("lifecycle_pair_interop",
       "two_managed_nodes_are_silent_until_each_is_active::case_3_c_cyclonedds",
       "native-lifecycle-pair-c-cyclonedds"),
    co("lifecycle_pair_interop",
       "two_managed_nodes_are_silent_until_each_is_active::case_4_cpp_cyclonedds",
       "native-lifecycle-pair-cpp-cyclonedds"),
    co("lifecycle_pair_interop",
       "two_managed_nodes_are_silent_until_each_is_active::case_5_c_xrce",
       "native-lifecycle-pair-c-xrce"),
    co("lifecycle_pair_interop",
       "two_managed_nodes_are_silent_until_each_is_active::case_6_cpp_xrce",
       "native-lifecycle-pair-cpp-xrce"),
    // The same image against stock `lifecycle_talker`: evidence for the same
    // cell, since it is the same image on the same RMW.
    co("lifecycle_pair_interop",
       "lifecycle_cli_answers_as_stock_lifecycle_talker::case_1_c",
       "native-lifecycle-pair-c-zenoh"),
    co("lifecycle_pair_interop",
       "lifecycle_cli_answers_as_stock_lifecycle_talker::case_2_cpp",
       "native-lifecycle-pair-cpp-zenoh"),
];

/// Which cell, if any, a case of `test` is evidence for. `None` when the binary
/// carries no map (it has one cell, so every case is that cell's) — callers
/// that need the difference ask [`is_mapped`] first.
pub fn owner_of_case(test: &str, case: &str) -> Option<&'static CaseOwner> {
    CASE_CELLS.iter().find(|o| o.test == test && o.case == case)
}

/// Does this binary carry a case → cell map?
pub fn is_mapped(test: &str) -> bool {
    CASE_CELLS.iter().any(|o| o.test == test)
}

/// The cases declared as evidence for one cell id.
pub fn cases_of(cell_id: &str) -> impl Iterator<Item = &'static str> {
    CASE_CELLS
        .iter()
        .filter(move |o| o.cell == cell_id)
        .map(|o| o.case)
}

/// Runtime interop/bridge cells only.
pub fn runtime_cells() -> impl Iterator<Item = &'static InteropCell> {
    CELLS
        .iter()
        .filter(|ic| matches!(ic.cell.tier, Tier::Runtime))
}

/// A nano coordinate `(platform, lang, rmw, workload)` — the granularity a test
/// binds to. Directions collapse (a cell may be exercised by an N2R and an R2N
/// case), so the binding is at coordinate level, not per-case.
pub type Coord = (u16, u16, u16, u16);

/// The distinct Runtime coordinates the given test's cells cover, per
/// `interop::CELLS`.
pub fn coords_for(test: &str) -> std::collections::BTreeSet<Coord> {
    CELLS
        .iter()
        .filter(|ic| ic.test == test && matches!(ic.cell.tier, Tier::Runtime))
        .map(|ic| {
            (
                ic.cell.platform.index(),
                ic.cell.lang.port_index(),
                ic.cell.rmw.index(),
                ic.cell.workload.port_offset(),
            )
        })
        .collect()
}

/// The interop cell with this id, if any.
pub fn by_id(id: &str) -> Option<&'static InteropCell> {
    CELLS.iter().find(|ic| ic.id == id)
}

/// Does `test` declare a Runtime cell at coordinate `(p, l, r, w)`? The runtime
/// per-case binding (issue 0352 / phase-324 W4.d): a test asserts, for each case
/// it actually runs, that the coordinate that case exercises is declared for it
/// in `interop::CELLS`. A case running a coordinate the SSoT does not list — the
/// 0341 defect-2 drift, seen from the test side — fails the running case.
pub fn test_covers(
    test: &str,
    p: PlatformId,
    l: crate::matrix::Lang,
    r: Rmw,
    w: crate::matrix::Workload,
) -> bool {
    coords_for(test).contains(&(p.index(), l.port_index(), r.index(), w.port_offset()))
}

/// Bind an interop test to `interop::CELLS`: assert the coordinates its `#[case]`s
/// exercise (`covered`, kept adjacent to the cases) are exactly those the list
/// declares for `test` (issue 0352 / phase-324 W4). Adding/retiring/mutating an
/// interop cell without tracking the test — or a test drifting from its cell's
/// declared coordinate (issue 0341 defect 2) — turns this RED.
///
/// Call it from a `#[test]` in the test binary; it needs no fixtures, so it runs
/// in tier 1 regardless of whether the runtime lane's ROS 2 / docker / QEMU
/// dependencies are present.
pub fn assert_test_bound(
    test: &str,
    covered: &[(
        PlatformId,
        crate::matrix::Lang,
        Rmw,
        crate::matrix::Workload,
    )],
) {
    let declared = coords_for(test);
    let actual: std::collections::BTreeSet<Coord> = covered
        .iter()
        .map(|(p, l, r, w)| (p.index(), l.port_index(), r.index(), w.port_offset()))
        .collect();
    assert_eq!(
        actual, declared,
        "interop test `{test}`: its #[case]s cover coordinates {actual:?}, but \
         interop::CELLS declares {declared:?} for this test — keep the cases and \
         interop::CELLS in sync (add/retire the row, or fix the drifted coordinate)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every cell here is Interop or Bridge — the whole point of the split.
    #[test]
    fn only_interop_or_bridge_kinds() {
        for c in CELLS {
            assert!(
                matches!(c.cell.kind, Kind::Interop | Kind::Bridge),
                "non-interop/bridge cell in interop::CELLS: {c:?}"
            );
        }
    }

    /// Stable ids are unique — they are the `Binding` key.
    #[test]
    fn ids_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in CELLS {
            assert!(seen.insert(c.id), "duplicate interop cell id: {}", c.id);
        }
    }

    /// Issue 1191 — every mapped case names a real Runtime cell OF THAT
    /// BINARY. A row pointing at another binary's cell, or at a cell that no
    /// longer exists, would attribute a live result to the wrong place, which
    /// is worse than the undercount the map replaces.
    #[test]
    fn case_owners_name_a_runtime_cell_of_their_own_binary() {
        for o in CASE_CELLS {
            if o.cell == NO_CELL {
                assert!(
                    !o.reason.is_empty(),
                    "`{}` of `{}` owns no cell and says no why — an unowned case \
                     is a decision, not an omission",
                    o.case,
                    o.test
                );
                continue;
            }
            assert!(
                o.reason.is_empty(),
                "`{}` of `{}` names cell `{}` AND a reason; the reason field is \
                 for NO_CELL rows only",
                o.case,
                o.test,
                o.cell
            );
            let cell = by_id(o.cell)
                .unwrap_or_else(|| panic!("no interop cell `{}` (case `{}`)", o.cell, o.case));
            assert!(
                matches!(cell.cell.tier, Tier::Runtime),
                "case `{}` names `{}`, which is not Tier::Runtime",
                o.case,
                o.cell
            );
            assert_eq!(
                cell.test, o.test,
                "case `{}` of `{}` names cell `{}`, whose test binary is `{}`",
                o.case, o.test, o.cell, cell.test
            );
        }
    }

    /// One case, one owner. Two rows for the same case would make a result
    /// count twice — and, with different cells, count for a cell that did not
    /// produce it.
    #[test]
    fn case_owners_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for o in CASE_CELLS {
            assert!(
                seen.insert((o.test, o.case)),
                "case `{}` of `{}` is claimed twice",
                o.case,
                o.test
            );
        }
    }

    /// Every binary hosting more than one Runtime cell is mapped, and every one
    /// of its cells owns at least one case. A cell owning none could never be
    /// recorded from a run again — the undercount of issue 1191, made
    /// permanent.
    #[test]
    fn every_shared_binary_maps_all_of_its_cells() {
        let mut per_test: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
        for c in runtime_cells() {
            per_test.entry(c.test).or_default().push(c.id);
        }
        for (test, ids) in per_test {
            if ids.len() < 2 {
                continue;
            }
            assert!(
                is_mapped(test),
                "`{test}` hosts {} Runtime cells ({ids:?}) and no CASE_CELLS row \
                 says which case is whose — every case would be evidence for \
                 every one of them (issue 1191)",
                ids.len()
            );
            for id in ids {
                assert!(
                    cases_of(id).next().is_some(),
                    "cell `{id}` shares binary `{test}` with others and owns no \
                     case — nothing could ever record it"
                );
            }
        }
    }

    /// Every carve-out reason is non-empty (audit GL-0029, mirrored from matrix.rs).
    #[test]
    fn gap_tiers_carry_reasons() {
        for c in CELLS {
            if let Tier::CarveOut(r) | Tier::BuildOnly(r) | Tier::Gated(r) = c.cell.tier {
                assert!(!r.is_empty(), "empty reason: {c:?}");
            }
        }
    }
}
