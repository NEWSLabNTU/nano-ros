//! Binary build helpers for integration tests
//!
//! Provides functions to build test binaries with caching support.

pub mod freertos;
pub mod nuttx;
pub mod threadx_linux;
pub mod threadx_riscv64;

use crate::{
    TestError, TestResult, build_dir,
    fixtures::{require::RequireFixture, staleness},
    project_root,
};
use duct::cmd;
use once_cell::sync::OnceCell;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn workspace_fixture_stamp_name(fixture_id: &str) -> String {
    format!(".nros-workspace-fixture.{fixture_id}.inputsig")
}

/// Cached path to the qemu-test binary
static QEMU_TEST_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-wcet-bench binary
static QEMU_WCET_BENCH_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-lan9118 binary
static QEMU_LAN9118_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-talker binary
static NATIVE_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-listener binary
static NATIVE_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 115.F — cached path to the custom-transport-talker example.
static NATIVE_CT_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 115.F — cached path to the custom-transport-listener example.
static NATIVE_CT_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 211.I — cached path to the `bridge-zenoh-to-xrce-fwd` fixture used by
/// the mixed-RMW bridge e2e (`tests/bridge_mixed_rmw.rs`).
static NATIVE_BRIDGE_ZENOH_XRCE_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Issue 0053 — cached path to the `bridge-zenoh-to-cyclonedds-fwd` fixture
/// (the stock-cyclonedds sibling of `bridge-zenoh-to-xrce-fwd`).
static NATIVE_BRIDGE_ZENOH_CYCLONEDDS_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 211.H — cached path to the `qos-override-pubsub` runtime-delivery
/// fixture (`packages/testing/nros-tests/bins/qos-override-pubsub`).
static NATIVE_QOS_OVERRIDE_PUBSUB_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 250 Wave 5 — cached path to the `declarative-safety-listener` fixture
/// (`packages/testing/nros-tests/bins/declarative-safety-listener`).
static NATIVE_DECLARATIVE_SAFETY_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 211 acceptance — cached path to the `ros2-string-interop` fixture
/// (`packages/testing/nros-tests/bins/ros2-string-interop`).
static NATIVE_ROS2_STRING_INTEROP_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-467 Q4 — the `/rosout` bridge probe.
static NATIVE_ROSOUT_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_LOG_ARENA_PROBE_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-lifecycle-node binary
static NATIVE_LIFECYCLE_NODE_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the `safety-chatter-talker` fixture bin (phase-277 W3.a —
/// was the talker `safety-e2e` feature build).
static NATIVE_TALKER_SAFETY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_E2E_FAULT_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_E2E_COMPANION_TALKER_CYCLONEDDS_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_TALKER_HEADER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached paths to the three `contract-monitor` parity-fixture bins
/// (RFC-0052 / phase-296 W3b.4/.5): rate-contract pub, age-contract sub, and
/// the `/diagnostics` observer.
static CONTRACT_MONITOR_PUB_BINARY: OnceCell<PathBuf> = OnceCell::new();
static CONTRACT_MONITOR_SUB_BINARY: OnceCell<PathBuf> = OnceCell::new();
static CONTRACT_MONITOR_ROUTE_BINARY: OnceCell<PathBuf> = OnceCell::new();
static CONTRACT_MONITOR_DIAGSINK_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-496 W1 -- the monitor-capacity bin, built with
/// `NROS_EXECUTOR_MAX_MONITORS=14` stated.
static MONITOR_CAPACITY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the `safety-chatter-listener` fixture bin (phase-277 W3.a —
/// was the listener `safety-e2e`-gated second `main`).
static NATIVE_LISTENER_SAFETY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// issue 0441 — the receive-side MessageInfo observer, plain and zero-copy.
static MESSAGE_INFO_OBSERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();
static MESSAGE_INFO_OBSERVER_ZERO_COPY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static MESSAGE_INFO_COMPONENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-talker binary with link-tls
static NATIVE_TALKER_TLS_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// issue 0711 — the peer-mode pair, built with the multicast transport ON.
static NATIVE_TALKER_PEER_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_LISTENER_PEER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-listener binary with link-tls
static NATIVE_LISTENER_TLS_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-action-server binary
static NATIVE_ACTION_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-action-client binary
static NATIVE_ACTION_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-service-server binary
static NATIVE_SERVICE_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-service-client binary
static NATIVE_SERVICE_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-service-client-callback binary (RFC-0041 / Phase 239)
static NATIVE_SERVICE_CLIENT_CALLBACK_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native-rs-custom-msg binary
static NATIVE_CUSTOM_MSG_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the bare-metal Rust talker witness's image
static QEMU_BSP_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

// Phase 169.4 — bare-metal MPS2-AN385 DDS fixture statics removed
// (Phase 97.3.mps2-an385 lineage; deleted with the Rust DDS retirement).

/// Cached path to the qemu-serial-talker binary
static QEMU_SERIAL_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-serial-listener binary
static QEMU_SERIAL_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 207 — cached path to the bare-metal XRCE talker binary.
static QEMU_TALKER_XRCE_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-talker binary
static XRCE_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-listener binary
static XRCE_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-service-server binary
static XRCE_SERVICE_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-service-client binary
static XRCE_SERVICE_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-action-server binary
static XRCE_ACTION_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-action-client binary
static XRCE_ACTION_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-large-msg-test binary
static XRCE_LARGE_MSG_TEST_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the zenoh-stress-test binary
static ZENOH_STRESS_TEST_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the zenoh-stress-test binary built with large subscriber buffer
static ZENOH_STRESS_TEST_LARGE_BUF_BINARY: OnceCell<PathBuf> = OnceCell::new();
static ZENOH_STRESS_TEST_SINGLE_THREAD_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-stress-test binary
static XRCE_STRESS_TEST_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the xrce-stress-test binary built with a large receive ring
static XRCE_STRESS_TEST_LARGE_BUF_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-bsp-large-msg-test binary
static QEMU_LARGE_MSG_TEST_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the px4-stub binary (Phase 233.4 — PX4 XRCE companion).
static PX4_STUB_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the px4 offboard-companion binary (Phase 233.4).
static PX4_COMPANION_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-talker binary
static C_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-listener binary
static C_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-service-server binary
static C_SERVICE_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-service-client binary
static C_SERVICE_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-service-client-callback binary (RFC-0041 / Phase 239)
static C_SERVICE_CLIENT_CALLBACK_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-action-server binary
static C_ACTION_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-action-client binary
static C_ACTION_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the raw-goal wire probe (issue 0454 / phase-354 W3)
static ACTION_RAW_GOAL_PROBE_BINARY: OnceCell<PathBuf> = OnceCell::new();
static C_COMPANION_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();
static C_COMPANION_LISTENER_CYCLONEDDS_BINARY: OnceCell<PathBuf> = OnceCell::new();
static CPP_COMPANION_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-xrce-talker binary
static C_XRCE_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the c-xrce-listener binary
static C_XRCE_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native Rust workspace Entry pkg binary.
static NATIVE_WORKSPACE_RUST_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_CYCLONEDDS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_XRCE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_PARAMS_XRCE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 264 W4c — cached path to the parameterised workspace Entry pkg binary.
static NATIVE_WORKSPACE_RUST_PARAMS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_QOS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_SIZING_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_BRIDGE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_BRIDGE_XRCE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 A1 (Track D) — cached paths to the cross-process service entries.
static NATIVE_WORKSPACE_RUST_SERVICE_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_SERVICE_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// issue 0096 (regression guard) — cached path to the in-process service entry.
static NATIVE_WORKSPACE_RUST_SERVICE_INPROCESS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// GitHub #7614 — cached path to the lone-peer-session loopback entry.
static NATIVE_WORKSPACE_RUST_PEER_LOOPBACK_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_MISS_WINDOW_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_MISS_WINDOW_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_MISS_WINDOW_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 A4 (Track D) — cached paths to the cross-process Fibonacci action entries.
static NATIVE_WORKSPACE_RUST_ACTION_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_ACTION_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 B2 (Track D) — cached path to the real-time multi-sched-task workspace Entry.
static NATIVE_WORKSPACE_RUST_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Issue 1733 — the derived-sched-task sibling of the realtime entry above.
static NATIVE_WORKSPACE_RUST_REALTIME_DERIVED_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_CHAIN_MERGES_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_CHAIN_MERGES_RESERVED_ENTRY_BINARY: OnceCell<PathBuf> =
    OnceCell::new();
static NATIVE_WORKSPACE_RUST_BOUNDED_CHAIN_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 A3 (Track D) — cached path to the managed (lifecycle) workspace Entry.
static NATIVE_WORKSPACE_RUST_LIFECYCLE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 B1 (Track D) — cached paths to the cross-process E2E-safety entries.
static NATIVE_WORKSPACE_RUST_REMAP_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_BEFORE_BOOT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_SAFETY_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_SAFETY_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_DEADLINE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 211.F — cached paths to the per-host workspace Entry pkg binaries.
static NATIVE_WORKSPACE_RUST_ENTRY_ROBOT1_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_RUST_ENTRY_ROBOT2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native C workspace Entry pkg binary.
static NATIVE_WORKSPACE_C_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 Track C — cached paths to the per-host C multihost entries.
static NATIVE_WORKSPACE_C_ENTRY_ROBOT1_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_ENTRY_PLACED_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_COMPANION_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static FREERTOS_WORKSPACE_COMPANION_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_DEADLINE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_DEADLINE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_ENTRY_PARAM_DEADLINE_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_ENTRY_ROBOT2_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_SERVICE_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_SERVICE_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_ACTION_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_ACTION_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-263 B6 — cached paths to the C custom-msg cross-process entries.
static NATIVE_WORKSPACE_C_CUSTOM_MSG_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_CUSTOM_MSG_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-263 B4 — cached paths to the C QoS-override cross-process entries.
static NATIVE_WORKSPACE_C_QOS_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_QOS_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 269 W1 — cached paths to the parameterised C/C++ workspace entries.
static NATIVE_WORKSPACE_C_PARAMS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_PARAMS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_PARAMS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 269 W2 — cached paths to the managed-node (lifecycle) C/C++ workspace entries.
static NATIVE_WORKSPACE_C_LIFECYCLE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_LIFECYCLE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 270 (#103) — cached path to the wrapper-managed C++ lifecycle entry.
static NATIVE_WORKSPACE_CPP_LIFECYCLE_MANAGED_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 269 W3 — cached paths to the E2E-safety C/C++ workspace entries (talker + listener).
static NATIVE_WORKSPACE_C_SAFETY_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_C_SAFETY_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_SAFETY_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_SAFETY_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 269 W4 — cached paths to the 2-sched-task sched-context C/C++ realtime workspace entries.
static NATIVE_WORKSPACE_C_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Issue 1733 — the native derived-sched-task C++ entry (`derived-sched-tasks-cpp`).
static NATIVE_WORKSPACE_CPP_DERIVED_SCHED_TASKS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-509 P10 -- the native LEVELS C++ entry (`levels-cpp`'s linux image).
static NATIVE_WORKSPACE_CPP_LEVELS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_LEVELS_S1_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_LEVELS_S1_FLAT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_LEVELS_BUDGET_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 272 W3 — cached path to the rclcpp-shape 2-sched-task realtime workspace entry.
static NATIVE_WORKSPACE_CPP_RCLCPP_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 273 W4 — cached path to the sub-node 2-group realtime workspace entry (RFC-0047 proof).
static NATIVE_WORKSPACE_CPP_SUBNODE_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// Phase 273 W4 — cached path to the sub-node portability workspace entry (RFC-0047 portability).
static NATIVE_WORKSPACE_CPP_SUBNODE_PORTABLE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-263 Track-B language matrix — cached paths to the C++ + MIXED projections of the
/// QoS-override and custom-message cross-process workspace entries.
static NATIVE_WORKSPACE_CPP_QOS_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_QOS_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_QOS_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_QOS_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_CUSTOM_MSG_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_CUSTOM_MSG_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_CUSTOM_MSG_TALKER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_CUSTOM_MSG_LISTENER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_SERVICE_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_SERVICE_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_ACTION_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_ACTION_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_SERVICE_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_SERVICE_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_ACTION_SERVER_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_ACTION_CLIENT_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-370 W3 — cached paths to the FreeRTOS POSIX simulator workspace
/// EMBEDDED entries (`nano_ros_entry(BOARD freertos-posix …)`), C and C++.
/// Host processes: FreeRTOS tasks are pthreads and the sockets are the host's,
/// so these are the freertos family's first entries with no QEMU behind them.
static FREERTOS_POSIX_WORKSPACE_C_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static FREERTOS_POSIX_WORKSPACE_C_ZENOH_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static FREERTOS_POSIX_WORKSPACE_CPP_LEVELS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static FREERTOS_AN536_WORKSPACE_CPP_LEVELS_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static FREERTOS_POSIX_WORKSPACE_CPP_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 C2a — cached path to the threadx-linux C workspace EMBEDDED entry
/// (`nano_ros_entry(BOARD threadx-linux …)`, the first embedded LAUNCH entry).
static THREADX_LINUX_WORKSPACE_C_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// issue 1286 follow-up — the rv-virt (riscv64 QEMU virt) sibling of the entry
/// above: the same pure-C `demo_bringup` entry, cross-built for the board.
static THREADX_RISCV64_WORKSPACE_C_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 C2b — cached path to the FreeRTOS (QEMU MPS2-AN385) C workspace embedded
/// entry (`nano_ros_entry(BOARD mps2-an385-freertos …)`, the first QEMU-cross entry).
static FREERTOS_WORKSPACE_C_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NUTTX_WORKSPACE_C_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-281 W3-nuttx — cached path to the 2-sched-task C++ realtime NuttX entry
/// (`realtime-cpp` nuttx_entry), run by `realtime_sched_tasks_cpp_nuttx_e2e.rs`.
static NUTTX_WORKSPACE_CPP_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-281 W3-nuttx — cached path to the 2-sched-task C realtime NuttX entry
/// (`realtime-c` nuttx_entry), run by `realtime_sched_tasks_c_nuttx_e2e.rs`.
static NUTTX_WORKSPACE_C_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-281 W3-nuttx — cached path to the 2-sched-task **Rust** realtime NuttX entry
/// (`realtime-rust` nuttx_entry), run by `realtime_sched_tasks_rust_nuttx_e2e.rs`.
static NUTTX_WORKSPACE_RUST_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NUTTX_RISCV_WORKSPACE_RUST_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 C2c — cached paths to the C++ embedded workspace entries (threadx-linux host
/// sim + FreeRTOS QEMU), the C++ siblings of the C2a/C2b C entries.
static THREADX_LINUX_WORKSPACE_CPP_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
static FREERTOS_WORKSPACE_CPP_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
/// phase-274 W3 (#126) — cached path to the 2-sched-task C++ realtime FreeRTOS entry
/// (`realtime-cpp`), run by `realtime_sched_tasks_cpp_freertos_e2e.rs`.
static FREERTOS_WORKSPACE_CPP_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-427 W12 (issue 1247) — cached path to the FREESTANDING subnode entry
/// (`realtime-cpp-subnode-portable`), inspected by
/// `subnode_freestanding_link.rs`. BUILD-ONLY: nothing boots it under QEMU, so
/// it has no `matrix::CELLS` row; the test reads the linked image.
static FREERTOS_WORKSPACE_CPP_SUBNODE_PORTABLE_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-281 W2 — cached path to the 2-sched-task C realtime FreeRTOS entry
/// (`realtime-c`), run by `realtime_sched_tasks_c_freertos_e2e.rs`.
static FREERTOS_WORKSPACE_C_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 C2c — cached path to the MIXED (C + C++ + Rust) threadx-linux embedded entry.
static THREADX_LINUX_WORKSPACE_MIXED_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 C2c — cached path to the MIXED FreeRTOS QEMU embedded entry (no_std Rust node).
static FREERTOS_WORKSPACE_MIXED_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native C++ workspace Entry pkg binary.
static NATIVE_WORKSPACE_CPP_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 Track C — cached paths to the per-host C++ multihost entries.
static NATIVE_WORKSPACE_CPP_ENTRY_ROBOT1_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_CPP_ENTRY_ROBOT2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native mixed C/C++ workspace Entry pkg binary.
static NATIVE_WORKSPACE_MIXED_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-263 Track C — cached paths to the per-host mixed multihost entries.
static NATIVE_WORKSPACE_MIXED_ENTRY_ROBOT1_BINARY: OnceCell<PathBuf> = OnceCell::new();
static NATIVE_WORKSPACE_MIXED_ENTRY_ROBOT2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Build the qemu-test example and return its path
///
/// Uses OnceLock to cache the build, so subsequent calls are fast.
pub fn build_qemu_test() -> TestResult<&'static Path> {
    QEMU_TEST_BINARY
        .get_or_try_init(|| {
            let root = project_root();
            let example_dir = root.join("packages/testing/nros-tests/bins/cdr-roundtrip-qemu");

            eprintln!("Building qemu-test...");

            let mut args = cargo_build_args();
            args.push("--target".to_string());
            args.push("thumbv7m-none-eabi".to_string());

            let output = cmd("cargo", args)
                .dir(&example_dir)
                .stderr_to_stdout()
                .stdout_capture()
                .unchecked()
                .run()
                .map_err(|e| TestError::BuildFailed(e.to_string()))?;

            if !output.status.success() {
                return Err(TestError::BuildFailed(
                    String::from_utf8_lossy(&output.stdout).to_string(),
                ));
            }

            let binary_path = example_dir.join(format!(
                "target/thumbv7m-none-eabi/{}/qemu-rs-test",
                cargo_target_profile_dir()
            ));

            if !binary_path.exists() {
                return Err(TestError::BuildFailed(format!(
                    "Binary not found after build: {}",
                    binary_path.display()
                )));
            }

            Ok(binary_path)
        })
        .map(|p| p.as_path())
}

/// Build an example from the examples directory
///
/// # Arguments
/// * `name` - Example directory name (e.g., "native-rs-talker")
/// * `binary_name` - Actual binary name (e.g., "talker")
/// * `features` - Optional features to enable
/// * `target` - Optional target triple (e.g., "thumbv7m-none-eabi")
///
/// # Returns
/// Path to the built binary
/// Verify a test-fixture binary was prebuilt — the only contract.
/// Tests must not compile fixtures inside their bodies; the build phase
/// belongs to `just build-test-fixtures`, which sequences cargo/cmake/west
/// invocations cooperatively instead of letting them race with the host's
/// QEMU + zenohd test load. Builds inside test bodies historically
/// stretched a 14 s test to 125 s on a saturated host.
/// phase-319 W3 (issue 0351) — read the build stage's failure marker for a
/// fixture artifact, if one was dropped.
///
/// `compile-check-fixtures.sh` writes `.build-failed` into the fixture's stamp
/// directory when its build fails, recording which builder failed. The resolver
/// walks up from the artifact because an artifact can sit several levels below
/// the stamp dir (`<id>/target/debug/bin`, `<id>/src/entry/entry`); the search
/// stops at the two known roots so it can never wander into an unrelated tree.
fn build_failure_marker(binary_path: &Path) -> Option<String> {
    // RFC-0070 R3 — the same derivation the writer and the stale probe use.
    let roots = [
        build_dir(crate::kind::COMPILE_CHECK, &[]),
        build_dir(crate::kind::CMAKE_FIXTURES, &[]),
    ];
    let mut cur = binary_path.parent()?;
    loop {
        // Only consider dirs beneath a known fixture root.
        if roots.iter().any(|r| cur.starts_with(r)) {
            let marker = cur.join(".build-failed");
            if let Ok(body) = std::fs::read_to_string(&marker) {
                return Some(body);
            }
        }
        cur = cur.parent()?;
        if roots.iter().any(|r| cur == r) || cur.as_os_str().is_empty() {
            return None;
        }
    }
}

/// [`require_prebuilt_binary`] for a caller that already selected its manifest
/// row — issue 0517 step 1.
///
/// Takes the row instead of re-deriving it from a path. The lane check is by
/// COORDINATE and the redirect is by `shared`/`slug`, both read off the row, so
/// nothing here needs a per-variant leaf directory to exist. That is the whole
/// reason `target_dir` survived phase B: `attribute_path` needed the leaf path
/// to tell two rows of one leaf apart, and this is the same answer without the
/// path.
///
/// `rel` is what cargo writes BELOW the artifact root (`[<triple>/]<profile>/
/// <bin>`) — the redirect is a root rewrite and never touches those components.
/// Issue 0608 — rewrite `rel`'s PROFILE component to the one the row's platform
/// is actually built at.
///
/// Every caller builds `rel` from `cargo_target_profile_dir()`, the AMBIENT
/// profile, because that is all a caller knows. But NuttX and FreeRTOS-QEMU
/// cargo fixtures carry a profile carve-out (`nros-minsizerel`), so a
/// group-built row for those platforms lives under a directory the ambient name
/// never spells — the binary was right there, one directory over, reported as
/// MISSING.
///
/// Done here rather than at the nine call sites for the reason the comment in
/// `require_prebuilt_binary` gives about its own redirect: the funnels are not
/// the whole class, and fixing a subset of resolvers is the #328 shape. The
/// leaf resolver and the staleness probe already apply the carve-out; this is
/// the third consumer that has to, and the last one that did not.
fn rel_at_row_profile(row: &crate::fixtures::groups::GroupRow, rel: &Path) -> PathBuf {
    let (platform, _lang, _rmw) = &row.coord;
    path_at_platform_profile(platform, rel)
}

/// [`rel_at_row_profile`] keyed by the PLATFORM alone: `rel` (or a whole path)
/// with its ambient profile component replaced by the one `platform` builds at.
/// The workspace chokepoint ([`require_prebuilt_workspace_binary`]) holds a
/// manifest row id rather than a `GroupRow`, so it asks this.
fn path_at_platform_profile(platform: &str, rel: &Path) -> PathBuf {
    let Some(profile) = nros_cargo_profile::platform_profile(platform) else {
        return rel.to_path_buf();
    };
    let want = nros_cargo_profile::target_dir(profile);
    let ambient = cargo_target_profile_dir();
    if want == ambient {
        return rel.to_path_buf();
    }
    // Replace only the component that IS the ambient profile dir. A blind
    // string replace would also rewrite a binary or triple that happened to
    // share the name.
    rel.iter()
        .map(|c| {
            if c == std::ffi::OsStr::new(&ambient) {
                std::ffi::OsString::from(&want)
            } else {
                c.to_os_string()
            }
        })
        .collect()
}

pub(crate) fn require_prebuilt_row_binary(
    row: &crate::fixtures::groups::GroupRow,
    rel: &Path,
) -> TestResult<PathBuf> {
    require_prebuilt_row_binary_in(
        row,
        rel,
        crate::fixtures::lane::run_coords(),
        AbsenceEnv::from_process_env(),
    )
}

/// [`require_prebuilt_row_binary`] with both ambient inputs supplied — issue
/// 1313. `lane: None` is an un-narrowed run.
pub(crate) fn require_prebuilt_row_binary_in(
    row: &crate::fixtures::groups::GroupRow,
    rel: &Path,
    lane: Option<&std::collections::BTreeSet<crate::fixtures::lane::Coord>>,
    env: AbsenceEnv,
) -> TestResult<PathBuf> {
    crate::fixtures::lane::require_row_in_lane_within(
        &row.coord,
        &row.dir,
        &row.artifact_root,
        lane,
    )?;
    let rel = rel_at_row_profile(row, rel);
    let binary_path = crate::fixtures::groups::row_resolved_dir(row).join(&rel);
    require_prebuilt_binary_checks_in(&binary_path, env)
}

pub(crate) fn require_prebuilt_binary(binary_path: &Path) -> TestResult<PathBuf> {
    // phase-340 W3 (issue 0482) — a coordinate-scoped RUN skips exactly the
    // manifest rows its lane's BUILD was told to omit. BEFORE the existence
    // check on purpose: the whole point is that an out-of-lane fixture reports
    // as skipped rather than as a missing binary. In-lane fixtures fall through
    // to every check below unchanged, so this can never launder "never built"
    // into "skipped" — see `fixtures::lane`.
    crate::fixtures::lane::require_in_lane(binary_path)?;
    // phase-340 B2 — and AFTER the lane check, also on purpose: lane narrowing
    // attributes a path to its manifest row via the LEAF artifact root, which
    // the redirect below replaces. Reordering these two silently disables
    // coordinate-scoped runs for every migrated platform.
    //
    // The redirect is at the chokepoint rather than at the two `build_example*`
    // funnels because the funnels are not the whole class: `bins/int32-sink`,
    // `bins/param-chatter-talker` and ~30 siblings spell their leaf `target/`
    // path inline, and each of those is a manifest row that the fixture build
    // will redirect the moment its platform is migrated. Fixing only the
    // funnels is the #328 shape (4 resolvers fixed, ~30 left).
    let binary_path = &crate::fixtures::groups::resolved(binary_path);
    require_prebuilt_binary_checks(binary_path)
}

/// The absence funnel for a build-stage artifact that no `build_*` resolver
/// names — a bespoke recipe's output (the per-edition `ros_editions` builds,
/// `just freertos build-fixture-extras`). Issue 1620.
///
/// NOT for an artifact only a `ci gate`-reachable recipe produces: this is a
/// RUNTIME resolver to `check-lane-contracts`, and a gated `test-all` would fail
/// on an artifact no lane in it builds. Give such an artifact a
/// `[[compile_check_fixture]]` row instead (issue 1656 did, for `borrowed_e2e`:
/// builder `fixture-script`) and resolve it with `require_compile_check`.
///
/// Those sites used to probe `path.is_file()` themselves and `skip!` on a
/// miss, which skipped in EVERY run — including a gated one, where an absent
/// in-lane fixture is a broken promise and must fail (issue 0584 part 2). The
/// rule lives in `absent_fixture_verdict_in`; this reaches it with the same
/// lane check first, so a site gets the gated panic, the light-tier skip, the
/// `.build-failed` marker and the out-of-lane skip without restating any of
/// them. Pair it with [`RequireFixture::require`](crate::fixtures::RequireFixture)
/// like any resolver.
///
/// `remedy` is the command that builds it, and lands in the message.
pub fn require_prebuilt_artifact(path: &Path, remedy: &str) -> TestResult<PathBuf> {
    crate::fixtures::lane::require_in_lane(path)?;
    if path.exists() {
        return Ok(path.to_path_buf());
    }
    absent_fixture_verdict_in(path, remedy, AbsenceEnv::from_process_env())
}

/// Everything both chokepoints do once the path is final: existence, the
/// build-failure marker, and the tier-aware skip. Split out so the row-keyed
/// entry point cannot drift from the path-keyed one.
/// The verdict for an ABSENT fixture, shared by every resolver.
///
/// issue 1129 / phase-450 W1 — this was inline in `require_prebuilt_binary_checks`
/// and `require_prebuilt_workspace_binary` had NONE of it: no `.build-failed`
/// marker check, no ~~`NROS_FIXTURES_OPTIONAL`~~ skip, and — the one that matters —
/// no `gate_promised_fixtures()` panic. So for every workspace-fixture call site
/// a GATED run returned a plain `Err`, which the call site turned into
/// `[SKIPPED] … not built`, and the lane greened having run nothing. That is the
/// exact silent-green this block exists to prevent, surviving in the sibling
/// resolver because the block was copied nowhere rather than shared.
///
/// One helper, called by both. A second spelling is what this repo keeps paying
/// for (the #282 / #326 class), so the fix is not to paste it across.
fn absent_fixture_verdict(binary_path: &Path, remedy: &str) -> TestResult<PathBuf> {
    absent_fixture_verdict_in(binary_path, remedy, AbsenceEnv::from_process_env())
}

/// The ambient inputs [`absent_fixture_verdict`] consults, read ONCE at the
/// resolver's boundary rather than from inside the decision — issue 1313.
///
/// # Why this is a parameter and not two `env::var_os` calls
///
/// `gated_absence_is_a_hard_failure` and `ungated_absence_is_a_recoverable_error`
/// are the two arms of one branch, so one of them has to make
/// `gate_promised_fixtures()` true and the other has to make it false. They did
/// that by WRITING to the process environment, on the stated grounds that
/// "nextest runs each test in its own process" — and under nextest that is
/// exactly right. Under plain `cargo test -p nros-tests --lib` the whole crate
/// shares one process and libtest runs the cases on threads, so each was
/// clobbering the other's precondition. Measured before this change, with the
/// filter narrowed to the pair so they are always co-scheduled: **49 of 60 runs
/// failed**, in both directions — the gated case reaching the `Err` arm, and the
/// ungated case reaching the panic. Diluted across 214 `--lib` cases that is the
/// ~1-in-213 flake issue 1313 was filed on, which is worse than a reliable
/// failure: a red that goes away on retry teaches people to retry.
///
/// It was also a latent UB site. `set_var`/`remove_var` are `unsafe` in edition
/// 2024 *precisely* because another thread may be in `getenv`, and the sibling
/// case here is that thread by construction.
///
/// So the decision takes its inputs. The tests drive the REAL resolver — that
/// part was right and is kept, because a test that reimplemented the branch
/// would pass with the wiring bypassed (issue 0196) — they simply hand it the
/// two booleans instead of shouting them through `environ`. There is no mutex,
/// no ordering requirement, and nothing left for a sibling to clobber:
/// `rg 'set_var|remove_var' packages/testing/nros-tests/src` now matches only
/// prose, this paragraph included. A mutex was the other option 1313 offered and
/// is the worse one — it keeps the shared mutable global and makes every future
/// reader of this branch responsible for remembering it.
///
/// The swept siblings, for the next person:
///
/// * `tests/init_api.rs` — SAFE and unchanged. One `static` `env_lock()` taken
///   by every live `#[test]` in the target, with RAII restore of the previous
///   value (`EnvGuard`); the one case that does not lock is `#[ignore]`d with an
///   empty body. That is 1313's option 2, done properly, and it is the right
///   shape there because the thing under test READS `ROS_DOMAIN_ID` &c. from the
///   process environment by design.
/// * `tests/rtos_e2e.rs::enable_router_session_log` — a DIFFERENT shape, and not
///   this bug. No sibling writes or clears `ZENOHD_LOG`; the write was guarded on
///   "still unset" and every generated case of the one `#[rstest]` that called it
///   wrote the same constant, so writers could not disagree; and the value selects
///   only whether the router keeps a log and at which level — never a verdict.
///   What remained was the formal `setenv`-during-`getenv` hazard, filed as issue
///   1394 and since FIXED by injection, the same way this one was: the filter is a
///   parameter of `ZenohRouter::start_on_with_log_filter`. The cost stated here —
///   "~64 spawn sites" — was a real count of `ZenohRouter::start*` call sites (74)
///   and a wrong inference: the filter only has to reach `start_on`, the test
///   reaches it through ONE helper with three call sites, and a defaulting wrapper
///   left the other 73 signatures alone.
///
/// (~~`NROS_FIXTURES_OPTIONAL`~~, the light tier's opt-out, used to be a third
/// input here. It turned an absent fixture into a skip, which is exactly the
/// skip-and-pass issue 1758 retired, so it is gone rather than kept as a knob.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AbsenceEnv {
    /// A gate has already PROMISED this lane's fixtures exist and are fresh.
    pub(crate) gate_promised: bool,
}

impl AbsenceEnv {
    /// What a real run is: the one place these two variables are read.
    fn from_process_env() -> Self {
        Self {
            gate_promised: gate_promised_fixtures(),
        }
    }
}

fn absent_fixture_verdict_in(
    binary_path: &Path,
    remedy: &str,
    env: AbsenceEnv,
) -> TestResult<PathBuf> {
    // phase-319 W3 (issue 0351) — a BROKEN fixture is not a skip in any tier.
    //
    // The light tier's skip is right for "this machine lacks the toolchain" and
    // wrong for "the build stage ran and FAILED", and until now the resolver
    // could not tell them apart: both present as a missing artifact. That is how
    // issue 0350 stayed green — `compile-check-fixtures.sh` was failing wholesale
    // while the lane people run locally reported skips.
    //
    // The build stage now drops a `.build-failed` marker beside the artifact when
    // a fixture's build fails, so the two cases are distinguishable. A marker
    // means the machine COULD build it and did not, which is a hard error
    // everywhere.
    if let Some(reason) = build_failure_marker(binary_path) {
        return Err(TestError::BuildFailed(format!(
            "Test fixture FAILED to build (not merely absent): {}\n\
             {}\n\
             This is a hard error in every tier — the build stage ran and could \
             not produce it. Fix the build; do not re-run with the fixture missing.",
            binary_path.display(),
            reason.trim(),
        )));
    }
    // Issue 0584 part 2 — an ABSENT in-lane fixture is not a skip.
    //
    // The ~500 `skip!` call sites turned this `Err` into `[SKIPPED] … not
    // prebuilt` (they are `unmet!` reds since issue 1758), so a lane whose
    // fixtures never got built reported skips and greened. That is the same silent-green shape as 0445 (an absorbing STALE
    // verdict) and 0196 (a gate narrower than the rule it enforces): the run
    // says nothing failed because nothing ran.
    //
    // A missing fixture is not an environment fact. It is a broken promise: a
    // gated run has already asserted, at `_require-fixtures` /
    // `check-fixtures-stale`, that this lane's fixtures exist and are fresh. If
    // one is missing anyway, either the gate's coverage is wrong or the build
    // stage failed quietly — both are bugs, and both must be loud.
    //
    // So when a gate context is present, PANIC rather than return: the panic
    // carries no `[SKIPPED]` marker, so no call site can launder it into a skip
    // and the junit rewrite counts it as the real failure it is. Ungated runs
    // (a bare `cargo nextest` on a developer box that built nothing) keep the
    // old `Err`, because there no one promised anything.
    //
    // Issue 1903 — `Build it:` prints the CALL SITE's `remedy`. It was a
    // literal `just build-test-fixtures` whatever the site passed, so
    // `require_prebuilt_artifact(.., "just cyclonedds build-rmw")` told a gated
    // run to type a command that does not build its artifact; the site's own
    // remedy reached only the ungated `Err` below. The row-keyed resolvers pass
    // `just build-test-fixtures` themselves, so their message is unchanged.
    if env.gate_promised {
        panic!(
            "Test fixture binary MISSING for an in-lane coordinate: {}\n\
             A gated run already asserted this lane's fixtures are built and \n\
             fresh, so this is a broken promise, not an environment skip.\n\
             THREE things it can be, in the order worth checking (issue 0588 \n\
             burned an issue cycle on the wrong one because this message \n\
             offered only the last two):\n\
             \n\
             1. the NAME is wrong. A test may be asking for a ROS NODE name \n\
                where the package's only `[[bin]]` is called something else \n\
                — `add_two_ints_server` is the node, `service-server` is the \n\
                binary. `find build examples -name <the name>` returning \n\
                nothing is evidence about the NAME, not about the builder.\n\
             2. the build failed quietly. Read the PER-STAGE log, \n\
                tmp/build-test-fixtures-*/<family>.log — the driver only \n\
                tails it on failure, so its own summary shows `== native ==` \n\
                and `== native == OK` one line apart, and a `build=0` line \n\
                from a DIFFERENT builder reads like this one's.\n\
             3. the staleness gate does not cover this row.\n\
             \n\
             Build it:   {remedy}\n\
             An absent fixture is a failure in every run (issue 1758); \n\
             narrow the lane instead if this coordinate is not meant to run.",
            binary_path.display()
        );
    }
    // Issue 1016 — an UNGATED run against a coordinate-scoped BUILD.
    //
    // We are here only when nothing promised these fixtures (the panic above
    // covers the gated case), i.e. a bare `cargo nextest` — which is what
    // CLAUDE.md's own triage advice tells you to type when re-running a red
    // cell SOLO. If the last fixture build recorded a narrow lane and this
    // artifact's coordinate is not in it, then "not prebuilt" is true and
    // useless: the fact is about the LANE, and the verdict a reader sees is
    // indistinguishable from a cell that ran and failed. `[SKIPPED:lane]` says
    // what actually happened, and is counted apart from `capability` (0584).
    //
    // Only on the failure path, and only against the build's OWN record — so
    // this cannot turn a present, fresh fixture into a skip, which is the
    // issue-0445 hazard.
    if let Some(reason) = crate::fixtures::lane::recorded_build_omits(binary_path) {
        crate::lane_skip!("not built: {}\n  {reason}", binary_path.display());
    }
    Err(TestError::FixtureNotBuilt(format!(
        "Test fixture binary not prebuilt: {}\n\
         Run `{remedy}` first.",
        binary_path.display()
    )))
}

fn require_prebuilt_binary_checks(binary_path: &Path) -> TestResult<PathBuf> {
    require_prebuilt_binary_checks_in(binary_path, AbsenceEnv::from_process_env())
}

/// [`require_prebuilt_binary_checks`] with its ambient inputs supplied — issue
/// 1313. Production always reaches it through the wrapper above; the
/// `fixture_absence_class_tests` pair reaches it directly, so both arms of the
/// branch can be exercised through the real resolver without either test
/// writing to the process environment the other one reads.
fn require_prebuilt_binary_checks_in(binary_path: &Path, env: AbsenceEnv) -> TestResult<PathBuf> {
    if binary_path.exists() {
        return Ok(binary_path.to_path_buf());
    }
    absent_fixture_verdict_in(binary_path, "just build-test-fixtures", env)
}

/// Did something already PROMISE that this lane's fixtures are present?
///
/// True when the run carries a lane scope — `NROS_TEST_SCOPE` (a name filter a
/// caller may pass to `test-all`) or `NROS_TEST_COORDS` (EVERY ci tier: tier 2
/// and nightly since phase-340 W3, tier 1 since phase-395 W19, which is why no
/// recipe sets `NROS_TEST_SCOPE` any more). Either way the run reached here
/// through `_require-fixtures` / `check-fixtures-stale`, so their presence
/// marks "a gate ran". This parenthetical said "tier 1 narrows by name", the
/// third copy of the premise W19 retired — see issue 1314.
fn gate_promised_fixtures() -> bool {
    std::env::var_os("NROS_TEST_SCOPE").is_some() || std::env::var_os("NROS_TEST_COORDS").is_some()
}

// The dep-info PARSE (`split_dep_info_line` / `dep_file_paths`) moved to
// `fixtures::staleness` in phase-395 W10, so the shadow cache key reads the
// compiler's recorded input set through the same reader this probe does rather
// than growing a second parser beside it. The mtime policy stays HERE, where it
// belongs — see `dep_file_newer_than_for`.

/// Detect-only staleness probe (issue 0147 / phase-278). Reads cargo's
/// `<binary>.d` dep-info file — the make-style `TARGET: DEP DEP …` list of
/// every source input (incl. shared crates + generated msg crates) cargo
/// records for its own incrementality — and returns the first source whose
/// mtime is newer than the binary. This reads the toolchain's recorded
/// dependency graph and `stat()`s files; it never invokes the compiler, so it
/// cannot trigger a rebuild.
///
/// Returns `None` (treated as fresh) when the `.d` is absent (non-cargo
/// binary / older cargo) or unreadable — no regression for callers that only
/// need the existence contract. A dep listed in the `.d` that no longer exists
/// on disk is ignored (conservative: a GC'd registry/intermediate path must
/// not flag a false-stale; an edited source is present with a newer mtime and
/// is caught).
fn dep_info_newer_source(binary_path: &Path) -> Option<PathBuf> {
    let Ok(bin_mtime) = fs::metadata(binary_path).and_then(|m| m.modified()) else {
        return None;
    };
    // phase-353 W2 — pass the artifact so a newer MTIME is checked by CONTENT
    // before it is called stale, and record the baseline when the verdict is
    // fresh. Recording here rather than at the call site keeps the two halves
    // (which deps were walked, and the verdict) in one place; splitting them is
    // how the arms diverged in issue 0442.
    let (newer, walked) = dep_file_newer_than_for(&binary_path.with_extension("d"), bin_mtime);
    let Some(newer) = newer else {
        // Fresh by mtime. Record/refresh the baseline NOW, while the artifact is
        // known good, so a later byte-identical rewrite has something to be
        // compared against. Recording only when something already looks newer
        // would leave the FIRST treadmill event with no baseline, which is the
        // event this exists to forgive.
        let _ = staleness::candidates_changed_content_policy(binary_path, &walked, true);
        return None;
    };
    // An mtime moved. Only the BYTES decide, through the one shared helper
    // (#147 / phase-286 W2, now in `staleness`) that the zephyr arm has used
    // since it was written. Called ONCE with the whole dep set, the way zephyr
    // calls it — per-dep calls would each rewrite the baseline with a single
    // entry.
    match staleness::candidates_changed_content_policy(binary_path, &walked, false) {
        Some(true) => Some(newer), // genuinely edited
        Some(false) => None,       // identical bytes: a rewrite, not an edit
        None => Some(newer),       // cannot tell → keep the old, strict answer
    }
}

// The exemption rule (which candidate mtimes are edit events and which are
// build side-effects) lives in `fixtures::staleness`, ONE spelling shared by
// every probe arm below. It used to live here as two predicates each arm
// called à la carte, and the arms diverged: `newest_source_after` skipped the
// in-place headers but not `OUT_DIR` products, the ninja arm the same, the
// dep-info arm both. That divergence is issue 0442 — every freertos /
// threadx-linux C and C++ zenoh fixture read STALE against a cbindgen header
// one arm was already exempting, so those cells stopped running and issue 0444
// hid behind them for as long as it lasted.

/// phase-363 W5 — the CONFIGURE inputs the Zephyr build itself recorded.
///
/// The leaf's candidate list cannot reach what west/cmake read to CONFIGURE the
/// image, and that set is neither small nor inert: measured on
/// `build-c-talker-cyclonedds`, ninja records 3291 in-repo configure inputs,
/// among them
///
///   * `cmake/NanoRos*.cmake` — the shared modules; an edit changes every image;
///   * the `nros` CLI itself — since phase-432 W2.6 it GENERATES the entry TU
///     for `nano_ros_node_register` too (`nros codegen entry-node`), which is
///     why `nros_codegen_tool_reconfigure()` puts it in
///     `CMAKE_CONFIGURE_DEPENDS` (issue 1018);
///   * the board snippets (`zephyr/snippets/nros-nsos/nsos.conf`), `cmake/find/*`.
///
/// A hand list cannot enumerate those without becoming a second copy of the
/// build graph, which is the guessing this phase exists to retire.
///
/// Returns PATHS for the content-aware check, deliberately NOT an mtime verdict.
/// The first cut compared mtimes here and reported every image stale, because at
/// 3291 files any `just format` or pull touches something — the treadmill #147
/// exists to avoid. A measured input set still needs a content comparison; the
/// two halves of "was this built from what is on disk" are independent.
///
/// Paths under the build root are skipped: they are this build's own output.
/// Whether a `build.ninja` line is the edge that regenerates `build.ninja`
/// itself (CMake's `RERUN_CMAKE`), whose implicit inputs (`| …`) are every
/// file the host configure read.
///
/// Issue 2707 -- matched by its OUTPUTS, never by a fixed prefix. CMake 3.x
/// writes `build build.ninja: RERUN_CMAKE | …`; CMake 4.x lists every
/// `cmake_install.cmake` beside it (`build build.ninja <dir>/cmake_install.cmake
/// …: RERUN_CMAKE | …`), so the old `starts_with("build build.ninja:")` found
/// no edge, the configure inputs went unwatched, and every Zephyr image read
/// fresh after a shared cmake module was edited.
fn is_build_ninja_edge(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("build ") else {
        return false;
    };
    let Some((outputs, _)) = rest.split_once(':') else {
        return false;
    };
    // Outputs before an implicit-output `|` and after it both count.
    outputs.split_whitespace().any(|o| o == "build.ninja")
}

fn ninja_configure_deps(build_root: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(build_root.join("build.ninja")) else {
        return Vec::new();
    };
    // `$` continues a line in ninja syntax; the edge is one logical line.
    let unfolded = text.replace("$\n", " ");
    let Some(line) = unfolded.lines().find(|l| is_build_ninja_edge(l)) else {
        return Vec::new();
    };
    let Some((_, deps)) = line.split_once('|') else {
        return Vec::new();
    };
    let root = crate::project_root();
    deps.split_whitespace()
        .map(Path::new)
        .filter(|p| p.is_absolute() && p.starts_with(&root) && !p.starts_with(build_root))
        .filter(|p| p.is_file())
        .map(|p| p.to_path_buf())
        .collect()
}

/// The first dependency listed in a make-style `.d` dep-info file whose mtime
/// is newer than `reference`, plus the dep list it walked (truncated at that
/// entry). The direct-cargo probe's input ([`dep_info_newer_source`], `.d` next
/// to the binary). Missing/unreadable `.d` → `None` (treated fresh).
///
/// phase-353 W2 direction (3) — the dep list comes back so the caller can put
/// the whole set through the CONTENT check. `git pull --rebase`,
/// `git stash push/pop` and a branch switch all rewrite tracked files whose
/// bytes are identical, and every prebuilt fixture then reads STALE for no
/// reason; a cold Zephyr leaf costs ~28 s (issue 0509, issue 0466).
///
/// mtime remains the cheap FIRST gate, so a warm tree does no extra work: the
/// content check runs only once something already looks newer.
fn dep_file_newer_than_for(
    dep_file: &Path,
    reference: std::time::SystemTime,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut walked: Vec<PathBuf> = Vec::new();
    for dep_path in staleness::dep_file_paths(dep_file) {
        if staleness::note_candidate(&dep_path) {
            continue;
        }
        walked.push(dep_path.clone());
        if let Ok(dep_mtime) = fs::metadata(&dep_path).and_then(|m| m.modified())
            && dep_mtime > reference
        {
            return (Some(dep_path), walked);
        }
    }
    (None, walked)
}

/// Existence contract PLUS a detect-only staleness check (issue 0147 /
/// phase-278): a fixture whose source is newer than its built binary
/// hard-fails "… is STALE" instead of silently running the old binary. Works
/// under ANY launcher (incl. a bare `cargo nextest run`), unlike the
/// `just test-all` preflight. Bypassable with `NROS_SKIP_FIXTURE_CHECK=1`
/// (same knob the preflight honours) for the "built them another way" case.
/// [`require_prebuilt_binary_fresh`] for a caller that already selected its row
/// (issue 0517 step 1). Same staleness probe, on the resolved path.
pub(crate) fn require_prebuilt_row_binary_fresh(
    row: &crate::fixtures::groups::GroupRow,
    rel: &Path,
) -> TestResult<PathBuf> {
    let resolved = require_prebuilt_row_binary(row, rel)?;
    if std::env::var_os("NROS_SKIP_FIXTURE_CHECK").is_some() {
        return Ok(resolved);
    }
    staleness::begin_probe();
    if let Some(newer) = dep_info_newer_source(&resolved) {
        return Err(staleness::stale_error(
            "Test fixture",
            &resolved,
            &newer,
            "Run `just build-test-fixtures` first \
             (or set NROS_SKIP_FIXTURE_CHECK=1 if you built it another way).",
        ));
    }
    staleness::record_fresh(&resolved).map_err(TestError::BuildFailed)?;
    // phase-395 W10 — shadow-mode cache observation, OFF unless
    // `NROS_FIXTURE_CACHE_SHADOW` is set. It records; it cannot skip anything,
    // it cannot serve anything, and it cannot fail this resolution. This arm
    // already HAS the row, so the coordinate comes from `row.coord` rather than
    // from re-attributing a path the shared group dir cannot attribute.
    crate::fixtures::cache_key::observe_row_and_record_if_enabled(row, &resolved);
    Ok(resolved)
}

pub(crate) fn require_prebuilt_binary_fresh(binary_path: &Path) -> TestResult<PathBuf> {
    if std::env::var_os("NROS_SKIP_FIXTURE_CHECK").is_some() {
        return require_prebuilt_binary(binary_path);
    }
    probe_prebuilt_binary_fresh(binary_path)
}

/// [`require_prebuilt_binary_fresh`] without the `NROS_SKIP_FIXTURE_CHECK`
/// bypass — the probe itself.
///
/// Split so the probe's own self-test is HERMETIC (issue 1651): it called the
/// bypassable entry point, so under a lane that exports the bypass — the
/// `host-tests` integration job does, for its whole `test-all` step —
/// `a_stale_verdict_reports_its_own_reasoning_and_its_age` got `Ok` for a
/// fixture it had just made stale, and went red for a reason about the
/// environment rather than the probe.
fn probe_prebuilt_binary_fresh(binary_path: &Path) -> TestResult<PathBuf> {
    let resolved = require_prebuilt_binary(binary_path)?;
    staleness::begin_probe();
    // phase-340 B2 — probe the RESOLVED path, not the authored one.
    // `require_prebuilt_binary` may have redirected a leaf-local path onto its
    // shared cargo group dir, and the `.d` dep-info file lives beside the
    // artifact cargo actually wrote. Probing the leaf path instead would find
    // no `.d`, report `None`, and treat every redirected fixture as fresh
    // forever — a museum binary with a passing freshness check, which is issue
    // 0196 in the resolver.
    // The AUTHORED path is what the manifest can attribute to a row (a shared
    // group dir names a platform, not a row), so the shadow observer below
    // keeps it while the probe uses the resolved one.
    let authored = binary_path;
    let binary_path: &Path = &resolved;
    if let Some(newer) = dep_info_newer_source(binary_path) {
        return Err(staleness::stale_error(
            "Test fixture",
            binary_path,
            &newer,
            "Run `just build-test-fixtures` first \
             (or set NROS_SKIP_FIXTURE_CHECK=1 if you built it another way).",
        ));
    }
    staleness::record_fresh(binary_path).map_err(TestError::BuildFailed)?;
    // phase-395 W10 — shadow-mode cache observation, OFF unless
    // `NROS_FIXTURE_CACHE_SHADOW` is set. It records; it cannot skip anything,
    // it cannot serve anything, and it cannot fail this resolution.
    crate::fixtures::cache_key::observe_and_record_if_enabled(authored);
    Ok(resolved)
}

// phase-336 — the profile table is `nros-cargo-profile`, shared with the CLI
// verb the build scripts and cmake call. These three used to re-implement it,
// which is how a test could look for a fixture in a directory the builder never
// wrote to.
fn cargo_profile_name() -> String {
    // EMPTY counts as unset. The justfile exports `NROS_CARGO_PROFILE := ""` so
    // the table owns the default (phase-336 W3) — but `env::var` returns
    // `Ok("")` for a set-but-empty variable, so `unwrap_or_else` never fires and
    // the profile name became "". Every fixture path then resolved through
    // `target//<binary>` and 110 tests reported their binary as not prebuilt.
    nros_cargo_profile::profile_or_default(env::var("NROS_CARGO_PROFILE").ok().as_deref())
}

pub(crate) fn cargo_target_profile_dir() -> String {
    nros_cargo_profile::target_dir(&cargo_profile_name())
}

/// The `target/` profile DIRECTORY a row's platform builds its cargo fixtures
/// into — the platform's carve-out when it has one, the ambient profile
/// otherwise.
///
/// Issue 1027 / issue 0608. A resolver that already holds its manifest row has
/// no reason to name a profile constant: the row carries the coordinate, and
/// `nros_cargo_profile::platform_profile` is THE platform→profile derivation
/// (its shell twin is `nros_cargo_platform_profile`). Naming
/// `NUTTX_RUST_PROFILE` at a call site is the same defect one level down — it
/// hardcodes an answer that a table already gives, so a platform whose carve-out
/// changes leaves the resolver looking in a directory the builder stopped
/// writing.
///
/// This is deliberately the SAME derivation [`rel_at_row_profile`] applies to a
/// caller-built `rel`, exposed so a resolver can ask "which profile is on disk?"
/// BEFORE it hands a path over — which is what the NuttX carve-out/ambient
/// choice needs.
pub(crate) fn row_profile_dir(row: &crate::fixtures::groups::GroupRow) -> String {
    let (platform, _lang, _rmw) = &row.coord;
    nros_cargo_profile::platform_profile(platform)
        .map(nros_cargo_profile::target_dir)
        .unwrap_or_else(cargo_target_profile_dir)
}

fn cargo_build_args() -> Vec<String> {
    let mut args = vec!["build".to_string()];
    args.extend(nros_cargo_profile::build_args(&cargo_profile_name()));
    args
}

/// phase-535 W4 (RFC-0122 D1) — the linux example pairs moved into the language
/// workspaces' behaviour bringups. A resolver asked for one of the moved leaves
/// (`linux/<lang>/{listener,service-*,action-*}`, plain build) answers with its
/// workspace image, through `fixtures::workspace_image` — the one place that
/// knows the mapping. The talker leaf is not moved: it is the road witness.
///
/// A leaf that still has a manifest row for `rmw` answers for itself, and so
/// does a leaf migrated to a one-package workspace whose image for `rmw`
/// builds its OWN `main` (an owned entry, RFC-0071 D19): the C++ service
/// client's hand-written `main` (the census case) and the C++ action client's
/// `NROS_TEST_GOAL_ORDER` (phase-535 W6). Their case names are pair roles, so
/// without this the pair image, a different program, would answer for them.
fn moved_linux_pair(name: &str, rmw: Rmw) -> Option<TestResult<PathBuf>> {
    let leaf = format!("examples/{name}");
    let rmw_name = match rmw {
        Rmw::Zenoh => "zenoh",
        Rmw::Xrce => "xrce",
        Rmw::Cyclonedds => "cyclonedds",
    };
    let leaf_answers = if project_root().join(&leaf).join("Cargo.toml").is_file() {
        // A cargo leaf's plain row for this RMW (a configured row — link-tls,
        // peer mode — is not the plain build this resolver is asked for).
        crate::fixtures::groups::select_rmw_row(&leaf, rmw).is_ok()
    } else {
        crate::fixtures::lane::manifest_rows()
            .iter()
            .any(|r| r.kind == "fixture" && r.dir == leaf && r.coord.2 == rmw_name)
            || crate::fixtures::migrated_leaf::owns_its_entry(&leaf, rmw_name)
    };
    if leaf_answers {
        return None;
    }
    linux_pair_workspace_image(name, rmw)
}

/// The pair role (and variant) a linux leaf case moved into (phase-535 W4),
/// or `None` for a case that is not one — the talker, which stays a witness
/// leaf (RFC-0122), is the case callers trip on.
fn linux_pair_role(
    case: &str,
) -> Option<(
    crate::fixtures::workspace_image::PairRole,
    Option<crate::fixtures::workspace_image::Variant>,
)> {
    use crate::fixtures::workspace_image::{PairRole, Variant};
    // phase-535 W6 — a `-callback` leaf was a VARIANT of its role (RFC-0122
    // D2): its own node package, an image of the same behaviour bringup.
    Some(match case {
        "listener" => (PairRole::Listener, None),
        "service-server" => (PairRole::ServiceServer, None),
        "service-client" => (PairRole::ServiceClient, None),
        "action-server" => (PairRole::ActionServer, None),
        "action-client" => (PairRole::ActionClient, None),
        "service-client-callback" => (PairRole::ServiceClient, Some(Variant::Callback)),
        "action-client-callback" => (PairRole::ActionClient, Some(Variant::Callback)),
        _ => return None,
    })
}

/// Whether a linux leaf case (`"listener"`, `"service-server"`, …) moved into
/// a workspace pair image, i.e. whether [`linux_pair_image`] resolves it. A
/// caller whose case is a runtime value asks this first and routes anything
/// else (the witness talker) to its leaf build — the one predicate, so no
/// test keeps its own list of moved roles.
pub fn is_linux_pair_role(case: &str) -> bool {
    linux_pair_role(case).is_some()
}

/// The workspace image of the linux pair role `name` (`linux/<lang>/<case>`),
/// or `None` when `name` is not a pair role.
fn linux_pair_workspace_image(name: &str, rmw: Rmw) -> Option<TestResult<PathBuf>> {
    use crate::{
        fixtures::workspace_image::resolve_coord_variant,
        matrix::{Lang, PlatformId, Rmw as MRmw},
    };
    let (lang, case) = name.strip_prefix("linux/")?.split_once('/')?;
    let lang = match lang {
        "rust" => Lang::Rust,
        "c" => Lang::C,
        "cpp" => Lang::Cpp,
        _ => return None,
    };
    let (role, variant) = linux_pair_role(case)?;
    let rmw = match rmw {
        Rmw::Zenoh => MRmw::Zenoh,
        Rmw::Xrce => MRmw::Xrce,
        Rmw::Cyclonedds => MRmw::Cyclonedds,
    };
    Some(resolve_coord_variant(
        PlatformId::Linux,
        lang,
        rmw,
        role,
        variant,
    ))
}

/// `moved_linux_pair` by (language dir, case): the workspace image of one
/// role of a linux pair, for a caller that names the old leaf's case
/// (`"listener"`, `"service-server"`, …). `lang` is `rust`, `c` or `cpp`.
pub fn linux_pair_image(lang: &str, case: &str, rmw: Rmw) -> TestResult<PathBuf> {
    linux_pair_workspace_image(&format!("linux/{lang}/{case}"), rmw).unwrap_or_else(|| {
        Err(TestError::BuildFailed(format!(
            "linux/{lang}/{case} is not a moved pair role (phase-535 W4)"
        )))
    })
}

#[cfg(test)]
mod linux_pair_role_tests {
    use super::*;

    /// The live-peer regression of 2026-11-10: interop's Cyclone helper asked
    /// `linux_pair_image` for the TALKER, which stays a witness leaf, and every
    /// `cyclone_pubsub_nano_to_ros2` run failed "not a moved pair role". The
    /// predicate callers ask first must say no to it and yes to the moved roles.
    #[test]
    fn talker_is_not_a_pair_role() {
        assert!(!is_linux_pair_role("talker"));
        assert!(linux_pair_image("c", "talker", Rmw::Cyclonedds).is_err());
        for case in ["listener", "service-server", "action-client-callback"] {
            assert!(is_linux_pair_role(case), "{case}");
        }
    }
}

/// Phase-531 W6 (RFC-0121 D8) — the prebuilt binary of a leaf migrated to a
/// single-node workspace, or `None` when `leaf` (repo-relative) is not one.
///
/// THE fallback every leaf resolver takes before its own `[[fixture]]` route:
/// [`build_example`], [`build_example_rmw`] and [`build_cmake_leaf_rmw`] (and
/// so every per-platform wrapper over them) call it first, and a resolver that
/// selects a configured row (`link-tls`, an `env`) calls it with that
/// [`LeafVariant`]. The row comes from `fixtures::migrated_leaf`; the path from
/// the row's own artifact root, with the same lane, stamp and staleness checks
/// every workspace resolver gets. The caller's binary name is not consulted: a
/// generated entry is named `<image>_entry`, and the row already says so.
///
/// [`LeafVariant`]: crate::fixtures::migrated_leaf::LeafVariant
pub fn migrated_leaf_binary(
    leaf: &str,
    rmw: Rmw,
    variant: crate::fixtures::migrated_leaf::LeafVariant<'_>,
) -> Option<TestResult<PathBuf>> {
    let row = crate::fixtures::migrated_leaf::select(leaf, rmw.coord_token(), variant)?;
    Some(row.and_then(|row| resolve_workspace_row_entry(&row, None)))
}

/// [`migrated_leaf_binary`] naming the executable, for a leaf whose image
/// builds an OWNED entry (RFC-0071 D19): on the CMake road its executable is
/// whatever the package's own `CMakeLists.txt` names, under the package's
/// binary dir; on the cargo road it is one of the package's own `[[bin]]`s,
/// which need not be named after the package (a two-image bench builds two).
pub fn migrated_leaf_binary_named(
    leaf: &str,
    rmw: Rmw,
    variant: crate::fixtures::migrated_leaf::LeafVariant<'_>,
    binary_name: &str,
) -> Option<TestResult<PathBuf>> {
    let row = crate::fixtures::migrated_leaf::select(leaf, rmw.coord_token(), variant)?;
    Some(row.and_then(|row| resolve_workspace_row_entry(&row, Some(binary_name))))
}

/// The binary a `[[workspace_fixture]]` row builds, from the row alone: its
/// artifact root, its cross `target` (Rust), and whether its entry is
/// generated (top of the cmake build dir) or owned (`src/<entry>/`).
fn resolve_workspace_row_entry(
    row: &crate::fixtures::migrated_leaf::LeafRow,
    binary_name: Option<&str>,
) -> TestResult<PathBuf> {
    let dir = crate::fixtures::groups::workspace_artifact_dir(&row.id)?;
    let entry = &row.entry;
    // RFC-0071 D19 — an image that names an OWNED entry builds that package,
    // not a generated `<image>_entry`. On the CMake road it is a subdirectory
    // of the generated root (`NanoRosWorkspace.cmake`: `pkg/<name>`), and its
    // executable is the one its own `CMakeLists.txt` names.
    let generated = !row.builds_owned_entry();
    // phase-531 W6 — the profile `workspace-fixtures-build.sh` builds the row
    // at: NuttX's carve-out (the 177.8.c miscompile dodge), the ambient
    // profile everywhere else. NOT `platform_profile`, which also names
    // FreeRTOS's leaf carve-out — the workspace builder does not apply it
    // (measured: the freertos rows land under `nros-relwithdebinfo`).
    let profile = crate::fixtures::lane::attribute_workspace_id(&row.id)
        .filter(|r| matches!(r.coord.0.as_str(), "nuttx" | "nuttx-riscv"))
        .map(|_| nros_cargo_profile::target_dir(nros_cargo_profile::NUTTX_RUST_PROFILE))
        .unwrap_or_else(cargo_target_profile_dir);
    // phase-535 W6 — the ROAD, not the language: a C/C++ row whose owned entry
    // is a cargo package lands where cargo puts it.
    let binary = match row.lang.as_str() {
        _ if row.builds_with_cargo() => {
            let name = binary_name.unwrap_or(entry);
            match crate::fixtures::baked_locator::row_str(&row.id, "target") {
                Some(triple) => dir.join(format!("{triple}/{profile}/{name}")),
                None => dir.join(format!("{profile}/{name}")),
            }
        }
        _ if row.image.is_empty() => dir.join(format!("src/{entry}/{entry}")),
        _ if !generated => dir
            .join("pkg")
            .join(entry)
            .join(binary_name.unwrap_or(entry)),
        _ => dir.join(entry),
    };
    require_prebuilt_workspace_binary(
        &row.id,
        &binary,
        &dir.join(workspace_fixture_stamp_name(&row.id)),
    )
}

pub fn build_example(
    name: &str,
    binary_name: &str,
    _features: Option<&[&str]>,
    target: Option<&str>,
) -> TestResult<PathBuf> {
    if target.is_none()
        && let Some(r) = moved_linux_pair(name, Rmw::Zenoh)
    {
        return r;
    }
    if let Some(r) = migrated_leaf_binary(
        &format!("examples/{name}"),
        Rmw::Zenoh,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
    ) {
        return r;
    }
    let root = project_root();
    let example_dir = root.join(format!("examples/{}", name));

    if !example_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Example directory not found: {}",
            example_dir.display()
        )));
    }

    let profile_dir = cargo_target_profile_dir();
    let rel = PathBuf::from(match target {
        Some(target) => format!("{target}/{profile_dir}/{binary_name}"),
        None => format!("{profile_dir}/{binary_name}"),
    });

    // issue 0517 step 3 — the PLAIN row of this leaf. `_features` has been an
    // ignored parameter since it was added, and this is what every caller of
    // this funnel actually means: the default-configuration build. Naming it
    // matters here more than anywhere else, because these are the multi-row
    // leaves — `examples/linux/rust/talker` has five — so this is the funnel
    // that would otherwise still need `<dir>/target` to be distinct from
    // `<dir>/target-zenoh`.
    let leaf = format!("examples/{name}");
    if crate::fixtures::groups::leaf_has_rows(&leaf) {
        let row = crate::fixtures::groups::select_row(
            &leaf,
            &crate::fixtures::groups::FixtureVariant::plain(),
        )?;
        return require_prebuilt_row_binary_fresh(row, &rel);
    }
    let binary_path = example_dir.join("target").join(&rel);

    // phase-278 W1 — native rust single-node fixtures carry a cargo `.d`
    // dep-info file; guard against a source-newer-than-binary stale build.
    require_prebuilt_binary_fresh(&binary_path)
}

/// Phase 118 — RMW selector for the per-feature collapsed example dirs.
///
/// Mirror of the per-feature `rmw-{zenoh,dds,xrce}` Cargo features
/// exposed by every `examples/<plat>/<lang>/<case>/Cargo.toml` after
/// the collapse. Build harness picks one feature + the matching
/// `--target-dir target-<rmw>/` so each RMW's incremental state stays
/// isolated from the others (same isolation pattern Phase 88 zero-copy
/// / safety-e2e use).
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Rmw {
    Zenoh,
    Xrce,
    /// Phase 11W — Cyclone DDS. Today exercised by the Zephyr
    /// `prj-cyclonedds.conf` overlay path; native / FreeRTOS /
    /// ThreadX wiring follows once those platforms grow a
    /// cyclonedds backend. (Phase 171.A removed the dead ~~`Rmw::Dds`~~
    /// dust-DDS variant — dust-DDS retired in Phase 169.)
    Cyclonedds,
}

impl Rmw {
    /// Cargo feature name (`rmw-zenoh` / `rmw-xrce` / `rmw-cyclonedds`).
    pub fn cargo_feature(self) -> &'static str {
        match self {
            Rmw::Zenoh => "rmw-zenoh",
            Rmw::Xrce => "rmw-xrce",
            Rmw::Cyclonedds => "rmw-cyclonedds",
        }
    }

    /// `--target-dir` suffix.
    pub fn target_dir(self) -> &'static str {
        match self {
            Rmw::Zenoh => "target-zenoh",
            Rmw::Xrce => "target-xrce",
            Rmw::Cyclonedds => "target-cyclonedds",
        }
    }

    /// `NROS_RMW` cmake cache value.
    pub fn cmake_value(self) -> &'static str {
        match self {
            Rmw::Zenoh => "zenoh",
            Rmw::Xrce => "xrce",
            Rmw::Cyclonedds => "cyclonedds",
        }
    }

    /// The `rmw` field's spelling in `examples/fixtures.toml` — the third
    /// element of a fixture COORDINATE.
    ///
    /// Delegates to [`cmake_value`](Self::cmake_value) rather than repeating the
    /// match: the manifest and `NROS_RMW` share one vocabulary, and that is a
    /// fact worth stating in code instead of leaving two identical tables to
    /// drift. A separate name because they are separate facts — if the manifest
    /// ever renames a backend, this is the one that moves.
    pub fn coord_token(self) -> &'static str {
        self.cmake_value()
    }

    /// Per-RMW C / C++ build dir name. Same isolation pattern as
    /// `target_dir()` but for cmake.
    pub fn build_dir(self) -> &'static str {
        match self {
            Rmw::Zenoh => "build-zenoh",
            Rmw::Xrce => "build-xrce",
            Rmw::Cyclonedds => "build-cyclonedds",
        }
    }
}

/// Phase 118 — resolve a prebuilt binary for a collapsed-shape example
/// built under a specific RMW feature.
///
/// `name` is the example dir under `examples/` (e.g. `"linux/rust/talker"`,
/// without a `<rmw>` axis). `binary_name` is the Cargo `[[bin]] name`.
/// The build is expected to live at
/// `examples/<name>/<rmw.target_dir()>/<profile>/<binary_name>` — the
/// harness asserts the binary exists, mirroring `require_prebuilt_binary`'s
/// contract. The actual `cargo build --no-default-features --features <rmw>
/// --target-dir <rmw.target_dir()>` invocation belongs to
/// `just <plat> build-fixtures`.
pub fn build_example_rmw(name: &str, binary_name: &str, rmw: Rmw) -> TestResult<PathBuf> {
    if let Some(r) = moved_linux_pair(name, rmw) {
        return r;
    }
    if let Some(r) = migrated_leaf_binary(
        &format!("examples/{name}"),
        rmw,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
    ) {
        return r;
    }
    let root = project_root();
    let example_dir = root.join(format!("examples/{}", name));

    if !example_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Example directory not found: {}",
            example_dir.display()
        )));
    }

    // issue 0517 phase B — the artifact root comes from the manifest ROW,
    // selected by the configuration this call already names, instead of from
    // `rmw.target_dir()`. The literal was the row's identity spelt as a
    // directory: correct only while every RMW variant authors `target-<rmw>`,
    // which is the column phase-340 W2.d deletes.
    //
    // Issue 1305 — `select_rmw_row`: a leaf picks its RMW by IMAGE
    // (`examples/linux/rust/*`): the zenoh build is the plain row and the
    // others are `image = "linux_<rmw>"` rows. (The feature-selected shape,
    // `--no-default-features --features rmw-<x>`, has no rows left since
    // phase F, and its selector is gone.)
    let leaf = format!("examples/{name}");
    if crate::fixtures::groups::leaf_has_rows(&leaf) {
        let row = crate::fixtures::groups::select_rmw_row(&leaf, rmw)?;
        let rel = PathBuf::from(format!("{}/{}", cargo_target_profile_dir(), binary_name));
        return require_prebuilt_row_binary_fresh(row, &rel);
    }
    let artifact_root = {
        // A leaf with no manifest row is not this manifest's to place. The live
        // case is `px4/rust/companion/*`, built by `just px4 build-fixtures` —
        // its own lane, its own SDK prerequisites, and no `[[fixture]]` row
        // anywhere. Refusing here would turn a working resolver into an error on
        // every host that has the px4 SDK; keeping the authored spelling is only
        // a fallback for builders the manifest does not describe.
        example_dir.join(rmw.target_dir())
    };
    let binary_path = artifact_root.join(format!("{}/{}", cargo_target_profile_dir(), binary_name));
    // phase-278 W1 — see build_example.
    require_prebuilt_binary_fresh(&binary_path)
}

/// Phase 118 — resolve a prebuilt binary for a collapsed-shape C / C++
/// example built under a specific RMW (cmake `-DNROS_RMW=<rmw>`).
///
/// `name` is the example dir under `examples/` (e.g. `"linux/c/talker"`).
/// `binary_name` is the cmake `add_executable` target name. The build
/// is expected to land at
/// `examples/<name>/<rmw.build_dir()>/<binary_name>`. The actual
/// `cmake -B build-<rmw> -S . -DNROS_RMW=<rmw> && cmake --build
/// build-<rmw>` invocation belongs to `just <plat> build-fixtures`.
pub fn build_example_cmake_rmw(name: &str, binary_name: &str, rmw: Rmw) -> TestResult<PathBuf> {
    if let Some(r) = moved_linux_pair(name, rmw) {
        return r;
    }
    build_cmake_leaf_rmw(&format!("examples/{}", name), binary_name, rmw)
}

/// The same resolution for a CMake C/C++ leaf that is NOT under `examples/`.
///
/// `rel_dir` is repo-relative (e.g.
/// `"packages/testing/nros-tests/bins/action-raw-goal-probe"`). Regression
/// probes are not examples — examples are standalone copy-out user projects —
/// but they are built by the same `fixtures-build.sh <plat> <lang> <rmw>` group
/// off a `[[fixture]]` row, so they must resolve by the same rule.
/// [`build_example_cmake_rmw`] is a thin wrapper over this, deliberately: one
/// locator, not a second spelling that drifts from it.
pub fn build_cmake_leaf_rmw(rel_dir: &str, binary_name: &str, rmw: Rmw) -> TestResult<PathBuf> {
    if let Some(r) = migrated_leaf_binary_named(
        rel_dir,
        rmw,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
        binary_name,
    ) {
        return r;
    }
    let root = project_root();
    let leaf_dir = root.join(rel_dir);

    if !leaf_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "CMake leaf directory not found: {}",
            leaf_dir.display()
        )));
    }

    let binary_path = leaf_dir.join(format!("{}/{}", rmw.build_dir(), binary_name));
    // phase-278 W2 — the cmake build dir (`build-<rmw>/`) is the binary's parent.
    require_prebuilt_binary_fresh_cmake(&binary_path)
}

/// Detect-only staleness probe for a cmake/ninja cell (issue 0147 /
/// phase-278). ninja folds the compiler's `-MD` dep lists into its binary
/// `.ninja_deps` log (no text `.d` files survive), so we read them back with
/// `ninja -t deps` — a pure QUERY that dumps the log, never a build. Returns
/// the first repo-local dependency whose mtime is newer than the binary.
///
/// `build_dir` is the binary's parent (`examples/<name>/build-<rmw>/`). Returns
/// `None` (fresh) when there is no `.ninja_deps` / `ninja` is unavailable /
/// the query fails — existence-only fallback, no regression. System headers
/// (`/usr/...`, outside the repo) are ignored: they never change and pulling
/// their mtime in would only add noise.
fn cmake_dep_info_newer_source(binary_path: &Path) -> Option<PathBuf> {
    let build_dir = binary_path.parent()?;
    if !build_dir.join(".ninja_deps").exists() {
        return None;
    }
    let bin_mtime = fs::metadata(binary_path).ok()?.modified().ok()?;
    // issue 0764 — gather the WHOLE candidate set before deciding, instead of
    // returning on the first newer mtime. The bytes get the last word (below),
    // and the content helper must be called ONCE with every input: called
    // per-dep it would rewrite the baseline with a single entry each time,
    // which is the divergence issue 0442 records.
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut newer: Option<PathBuf> = None;
    // The `ninja -t deps` QUERY and its repo-local filter live in
    // `staleness::ninja_dep_paths` since phase-395 W10 — one reader, so the
    // shadow cache key measures the same set this arm probes. The mtime policy
    // and the exemption accounting stay here.
    for dep_path in staleness::ninja_dep_paths(build_dir) {
        if staleness::note_candidate(&dep_path) {
            continue;
        }
        if newer.is_none()
            && let Ok(dep_mtime) = fs::metadata(&dep_path).and_then(|m| m.modified())
            && dep_mtime > bin_mtime
        {
            newer = Some(dep_path.clone());
        }
        candidates.push(dep_path);
    }
    // Sources compiled into the fixture by a Rust dep's `build.rs` (via the `cc`
    // crate) are INVISIBLE to ninja's dependency graph above: corrosion invokes
    // `cargo` as one opaque custom command, so `ninja -t deps` never lists e.g.
    // `zpico.c`. A committed edit to that C surface therefore slips past this
    // gate and the fixture runs as a museum binary showing the pre-edit
    // behaviour (issue 0391 — the issue-0196 "watch the same inputs" rule, one
    // level deeper). Close it for the zpico (zenoh-pico) C shim, the one
    // purely-cargo C surface these fixtures link.
    let (zpico_newer, zpico_candidates) = zpico_c_inputs(binary_path, bin_mtime);
    candidates.extend(zpico_candidates);
    let newer = newer.or(zpico_newer);

    // issue 1005 — the arm above asks the BUILD SCRIPT what it READ. That is a
    // different question from what the build script was COMPILED FROM, and the
    // second question has no `rerun-if-changed` answer at all: a build-script
    // DEPENDENCY crate is tracked by cargo through its unit graph, never as a
    // recorded path. `Z_TRANSPORT_LEASE_MS` lives in `nros-zpico-build`, which
    // appears in none of the 41 entries `zpico-sys` records, so every FreeRTOS
    // zenoh fixture read FRESH for ten days while baking a lease value issue
    // 0906 had measured as delivery-breaking (19 of 77 heard vs 77 of 77).
    //
    // Cargo already wrote the complete answer next to the artifact: the
    // corrosion staticlib's own dep-info (`<profile>/libnros_c.d`), which lists
    // EVERY rustc input for that unit — the target-side crates, the C shim the
    // `cc` crate compiled, AND the whole build-script closure
    // (`nros-zpico-build`, `nros-board-build`, `nros-cc-flags`,
    // `nros-build-paths`). So this is the same "ask the tool that owns the
    // graph" move phase-363 made for the `cc` inputs, one level up, read
    // through the SAME `.d` helper the pure-cargo and Zephyr arms already use.
    //
    // Derived, not authored: nothing here enumerates a crate, so a build script
    // that gains a dependency tomorrow is covered without anyone remembering.
    // That is what direction (2) in the issue could not promise, and it is why
    // this needs no generated list + gate the way issue 0627's CLI closure did
    // — that one had to be authored because `source_stamp.rs` cannot shell
    // `cargo metadata`; here cargo has already left its resolve on disk.
    let (cargo_newer, cargo_candidates) = cargo_rust_inputs(build_dir, bin_mtime);
    candidates.extend(cargo_candidates);
    let newer = newer.or(cargo_newer);

    // issue 0764 — the CONTENT decides, through the same shared helper the
    // cargo dep-info arm (`dep_info_newer_source`) and the zephyr arm already
    // use. Before this, THIS arm compared raw mtimes while the build compared
    // bytes: `copy_if_different` correctly skips a byte-identical archive, so
    // nothing relinks, so the binary's mtime stays older than a source whose
    // mtime moved — and the verdict was unclearable BY CONSTRUCTION. Rebuilding
    // could not fix it, which is what separated 0764 from the documented mtime
    // treadmill.
    let Some(newer) = newer else {
        // Fresh by mtime: record/refresh the baseline now, while the artifact is
        // known good, so the FIRST later byte-identical rewrite has something to
        // compare against. Same reasoning as the cargo arm.
        let _ = staleness::candidates_changed_content_policy(binary_path, &candidates, true);
        return None;
    };
    match staleness::candidates_changed_content_policy(binary_path, &candidates, false) {
        Some(true) => Some(newer), // genuinely edited
        Some(false) => None,       // identical bytes: a rewrite, not an edit
        None => Some(newer),       // cannot tell → keep the old, strict answer
    }
}

/// The zpico C shim (`zpico-sys/c/**`) is compiled by `zpico-sys`'s `build.rs`,
/// not by the fixture's cmake/ninja graph, so [`cmake_dep_info_newer_source`]
/// cannot see it. When the fixture is a zenoh-backed cmake build (cyclone
/// fixtures don't link zpico → gate on the `build-zenoh` marker to avoid false
/// stales), compare every `.c`/`.h` under `zpico-sys/c/` against the binary
/// mtime and report the first newer one. Detect-only; never builds.
/// issue 0764 — returns BOTH halves of one resolution: the first input whose
/// mtime is newer than the binary, and the full candidate set to content-hash.
///
/// One function rather than a `_newer` and a `_candidates` sibling, because two
/// functions resolving the same input set is how the probe arms diverged in the
/// first place (issue 0442): the answer and the evidence for it must come from
/// the same walk, or a later edit to one will silently not reach the other.
fn zpico_c_inputs(
    binary_path: &Path,
    bin_mtime: std::time::SystemTime,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let Some(build_dir) = binary_path.parent() else {
        return (None, Vec::new());
    };
    if !build_dir.to_string_lossy().contains("zenoh") {
        return (None, Vec::new());
    }

    // phase-363 — ASK the tool that owns the graph. `zpico-sys`'s `build.rs`
    // drives the `cc` crate, which emits `cargo:rerun-if-changed` for every path
    // it read; cargo stores that verbatim in the build script's `output`. That
    // set is what the build ACTUALLY consumed, and it is strictly broader than
    // the walk below ever was: it names `nros-platform-api/include` and
    // `config/*/nros-platform.toml`, neither under `zpico-sys/c` nor a `.c`/`.h`,
    // so a platform-config edit used to slip past this gate entirely.
    let recorded = zpico_recorded_inputs(build_dir);
    // issue 2138 — the recorded set has the same unclearable case issue 1710
    // closed for the cargo arm: an edit the build script re-ran over and that
    // changed nothing it emits. See `zpico_recorded_link_cover`.
    if let Some(covered) = zpico_recorded_link_cover(build_dir, &recorded, bin_mtime) {
        for _ in 0..covered {
            staleness::note_link_covered();
        }
        return (None, Vec::new());
    }
    if !recorded.is_empty() {
        let newer = recorded
            .iter()
            .find_map(|p| newest_path_after(p, bin_mtime));
        // The recorded set may name DIRECTORIES as well as files; the content
        // helper expands them itself (`collect_source_files`), the same way the
        // zephyr arm passes its candidates.
        return (newer, recorded);
    }

    // Bootstrap only: no build script output found, so nothing has recorded an
    // answer for this tree yet. Fall back to the hand-authored walk, which is
    // over-broad and therefore fails SAFE — the same reasoning W4 records for
    // needing a pre-build answer to bootstrap a row that has never built.
    //
    // Measured 2026-08-17: all 76 zenoh fixture build dirs carry a
    // `zpico-sys-*/output`, each with >= 5 in-repo entries, so this arm is
    // unreachable for a built fixture. That is exactly why it announces itself
    // — an arm that never runs is also an arm nobody notices has started
    // running, and a corrosion layout change is all it would take.
    staleness::note_unmeasured_input_set();
    let c_root = zpico_manifest_dir().join("c");
    let newer = newest_source_after(&c_root, bin_mtime);
    (newer, vec![c_root])
}

/// issue 2138 — whether the binary already links what `zpico-sys`'s build
/// script last produced from `recorded`, and if so how many inputs that answers.
///
/// `recorded` names DIRECTORIES as well as files (`nros-zpico-build/src`), so
/// an edit to a build-dependency crate reaches this arm too. When that edit
/// changes nothing the script emits, the build ends correctly with an old
/// binary: cargo re-runs the script and rebuilds the staticlib, cmake's
/// `copy_if_different` keeps the old copy, and ninja relinks nothing. The
/// content arm then sees a source whose bytes really changed and calls the
/// fixture STALE, and no build can clear it (measured: `rosout-talker-c`, nine
/// consecutive verdicts against `nros-zpico-build/src/lib.rs`).
///
/// Answered here, not compared, when both hold:
///
/// 1. every build-script `output` is at least as new as everything under every
///    recorded path — the script ran after the last edit;
/// 2. some cargo unit of this build both postdates that `output` and passes
///    [`cargo_unit_link_cover`] — the staticlib built from the script's result
///    is what the binary links.
///
/// Anything short of both returns `None`, and the recorded set goes through
/// the normal arm.
fn zpico_recorded_link_cover(
    build_dir: &Path,
    recorded: &[PathBuf],
    bin_mtime: std::time::SystemTime,
) -> Option<usize> {
    if recorded.is_empty() {
        return None;
    }
    let scope = CargoScope::of(build_dir);
    let mut script_ran: Option<std::time::SystemTime> = None;
    for output in find_build_script_outputs(build_dir, "zpico-sys-", &scope, 0) {
        let m = fs::metadata(&output).ok()?.modified().ok()?;
        script_ran = Some(script_ran.map_or(m, |s| s.min(m)));
    }
    let script_ran = script_ran?;
    for input in recorded {
        if newest_mtime_under(input, 0)? > script_ran {
            return None; // (1) an input moved after the script's last run
        }
    }
    let linked = cargo_unit_dep_files(build_dir).into_iter().any(|dep_file| {
        let after_script = fs::metadata(dep_file.with_extension("a"))
            .and_then(|m| m.modified())
            .is_ok_and(|m| m >= script_ran);
        after_script && cargo_unit_link_cover(build_dir, &dep_file, bin_mtime).is_some()
    });
    linked.then_some(recorded.len()) // (2)
}

/// The newest mtime of `p` or of anything under it. `None` when something
/// cannot be read, so a caller deciding "nothing moved" fails toward the
/// normal arm. Bounded; symlinks are not followed.
fn newest_mtime_under(p: &Path, depth: usize) -> Option<std::time::SystemTime> {
    // treewalk-exempt: `p` is an input cargo recorded (`rerun-if-changed`), and
    // everything under an input is that input, wherever it lives.
    const MAX_DEPTH: usize = 12;
    let meta = fs::symlink_metadata(p).ok()?;
    let mut newest = meta.modified().ok()?;
    if meta.is_dir() {
        if depth > MAX_DEPTH {
            return None;
        }
        for entry in fs::read_dir(p).ok()?.flatten() {
            newest = newest.max(newest_mtime_under(&entry.path(), depth + 1)?);
        }
    }
    Some(newest)
}

/// `zpico-sys`'s manifest dir — the base a RELATIVE `rerun-if-changed` entry is
/// written against (cargo resolves them from `CARGO_MANIFEST_DIR`).
///
/// Spelled once and shared by both arms of the probe, so the recorded-input
/// resolution and the bootstrap walk cannot disagree about where that crate is.
fn zpico_manifest_dir() -> PathBuf {
    project_root().join("packages/rmw/zenoh/zpico-sys")
}

/// In-repo paths `zpico-sys`'s build script recorded as its inputs.
///
/// Cargo writes `cargo:rerun-if-changed=<path>` lines into
/// `<target>/<profile>/build/zpico-sys-<hash>/output`. Corrosion puts that tree
/// somewhere under the cmake build dir, and the hash and profile both vary, so
/// the file is located by shape rather than by a spelled path.
fn zpico_recorded_inputs(build_dir: &Path) -> Vec<PathBuf> {
    let root = project_root();
    let mut out = Vec::new();
    let scope = CargoScope::of(build_dir);
    for output in find_build_script_outputs(build_dir, "zpico-sys-", &scope, 0) {
        let Ok(text) = fs::read_to_string(&output) else {
            continue;
        };
        for line in text.lines() {
            // `cargo::` is the modern spelling, `cargo:` the legacy one; the cc
            // crate still emits the legacy form, and a probe that knew only one
            // would silently record nothing.
            let Some(rest) = line
                .strip_prefix("cargo::rerun-if-changed=")
                .or_else(|| line.strip_prefix("cargo:rerun-if-changed="))
            else {
                continue;
            };
            // Issue 0696 — resolve a RELATIVE entry against the crate that
            // RECORDED it, never against the process CWD.
            //
            // `Path::canonicalize` resolves a relative path against the current
            // directory, and a nextest binary runs with CWD =
            // `packages/testing/nros-tests`. `zpico-sys`'s build script records
            // `rerun-if-changed=src/lib.rs` — its OWN lib.rs — so that entry
            // resolved to the TEST HARNESS's `src/lib.rs`, a file in no
            // fixture's dependency graph. It then passed the in-repo filter
            // below (it really is in-repo), joined the input set, and every
            // native C/C++ fixture read STALE against it after any pull that
            // rewrote that file. No build could clear it, because no build
            // compiles the harness into a C executable.
            //
            // Of the 18 distinct relative entries this output records, that was
            // the ONLY one that resolved from the test CWD — the rest
            // (`cbindgen.toml`, `c/zpico/zpico.c`, …) failed to canonicalize and
            // were silently skipped. One wrong file, always the same one, and
            // the real inputs missing.
            let raw = PathBuf::from(rest.trim());
            let candidate = if raw.is_absolute() {
                raw
            } else {
                zpico_manifest_dir().join(raw)
            };
            // Only in-repo inputs: a system header changing is not this tree's
            // staleness, and `..` segments are why this canonicalizes first.
            let Ok(path) = candidate.canonicalize() else {
                continue;
            };
            if path.starts_with(&root) && !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// `<dir>/**/build/<prefix><hash>/output`, bounded so a deep cmake tree cannot
/// turn a staleness probe into a full-tree walk. `scope` keeps it out of
/// sibling leaves' folders in the shared group dir (issue 1954).
fn find_build_script_outputs(
    dir: &Path,
    prefix: &str,
    scope: &CargoScope,
    depth: usize,
) -> Vec<PathBuf> {
    // treewalk-exempt: searches a cargo target dir for build-script `output`
    // files, which are build output; bounded by depth and `CargoScope`.
    const MAX_DEPTH: usize = 8;
    let mut found = Vec::new();
    if depth > MAX_DEPTH {
        return found;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // issue 1005 — `is_dir()` (which STATS, following symlinks), never
        // `entry.file_type()` (which LSTATS). Since the phase-340 shared cargo
        // group dir landed, a cross-platform leaf's `build-<rmw>/cargo` is a
        // SYMLINK into `build/corrosion-cargo/<platform>/<hash>/`, so an
        // lstat-based walk stopped at it and this returned EMPTY for every
        // FreeRTOS / NuttX / ThreadX fixture. The caller then fell through to
        // its hand-authored bootstrap walk — the arm whose doc comment says it
        // should be unreachable for a built fixture, announcing itself via
        // `note_unmeasured_input_set()`. It had been running for the whole
        // cross-compiled half of the tree.
        if !path.is_dir() || !scope.admits(&path) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(prefix) {
            let output = path.join("output");
            if output.is_file() {
                found.push(output);
            }
            continue;
        }
        found.extend(find_build_script_outputs(&path, prefix, scope, depth + 1));
    }
    found
}

/// issue 1005 — the cargo-side input closure of a cmake/corrosion fixture,
/// read from the dep-info cargo wrote for the staticlib it links.
///
/// The Rust half of a C/C++ fixture is one opaque `cargo` custom command as far
/// as ninja is concerned, so [`cmake_dep_info_newer_source`]'s ninja arm never
/// sees a single `.rs`. `zpico_c_inputs` closes part of that by replaying what
/// `zpico-sys`'s build script RECORDED, but a recorded `rerun-if-changed` path
/// can only ever name what a build script READ — never the crates the build
/// script itself was COMPILED FROM. That is the class issue 1005 measured:
/// `nros-zpico-build` is a build-DEPENDENCY, tracked correctly by cargo's unit
/// graph and absent from every recorded path.
///
/// Cargo's own dep-info for the staticlib carries both halves. Measured on
/// `examples/mps2-an385-freertos/c/talker/build-zenoh` (2026-09-04),
/// `libnros_c.d` lists 236 in-repo inputs including `packages/core/**` (65),
/// `zpico-sys/c/**` (14) and the build-script closure
/// (`nros-zpico-build/src/lib.rs`, `nros-board-common/src/*`,
/// `nros-cc-flags/src/lib.rs`, `nros-build-paths/src/lib.rs`).
///
/// Returns BOTH halves of one resolution — first newer input, and the whole
/// candidate set to content-hash — for the same reason `zpico_c_inputs` does:
/// two functions resolving one input set is issue 0442.
///
/// Empty when no cargo profile dir is found (a fixture with no Rust half, or a
/// layout this cannot recognise): "nothing was measured", never "nothing
/// changed" — and the arms above still apply.
fn cargo_rust_inputs(
    build_dir: &Path,
    bin_mtime: std::time::SystemTime,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut newer: Option<PathBuf> = None;
    for dep_file in cargo_unit_dep_files(build_dir) {
        // issue 1710 — a unit whose rebuild the binary already LINKS answers
        // its own inputs. See `cargo_unit_link_cover`.
        if let Some(covered) = cargo_unit_link_cover(build_dir, &dep_file, bin_mtime) {
            for _ in 0..covered {
                staleness::note_link_covered();
            }
            continue;
        }
        // issue 0764's rule, and the reason this does NOT call
        // `dep_file_newer_than_for`: that helper RETURNS at the first newer
        // entry, so its `walked` list is truncated there. The ninja arm above
        // deliberately gathers the WHOLE set before deciding, because the
        // content helper must be called once with every input — measured here
        // at 139 of 236 in-repo inputs surviving the early return, with
        // `nros-zpico-build/src/lib.rs` among the 97 that did not.
        for dep_path in staleness::dep_file_paths(&dep_file) {
            if staleness::note_candidate(&dep_path) {
                continue;
            }
            if candidates.contains(&dep_path) {
                continue; // `libnros_c.d` and `libnros_cpp.d` overlap heavily
            }
            if newer.is_none()
                && let Ok(dep_mtime) = fs::metadata(&dep_path).and_then(|m| m.modified())
                && dep_mtime > bin_mtime
            {
                newer = Some(dep_path.clone());
            }
            candidates.push(dep_path);
        }
    }
    (newer, candidates)
}

/// issue 1710 — whether the binary already links what cargo last built from
/// `dep_file`'s inputs, and if so how many inputs that answers.
///
/// The build judges by CONTENT at every step: cargo rebuilds the staticlib
/// when an input moves, cmake copies it into the build dir only if the bytes
/// differ (`copy_if_different`), and ninja relinks only when that COPY moves.
/// So an edit that changes no object code — `rustfmt` reflowing a comment —
/// legitimately ends with an old, correct binary. The source-content arm then
/// sees a source whose bytes really did change and calls the fixture STALE,
/// and no build can ever clear it (measured: `c_service_server` held its
/// 08:14 mtime against an 08:40 `libnros_cpp.a` that `cmp` called identical).
///
/// Those inputs are answered here, not compared, when all three hold:
///
/// 1. cargo's own output (`<stem>.a` beside `<stem>.d`) is at least as new as
///    every input the `.d` lists — cargo ran after the last edit;
/// 2. every copy of that archive in the cmake build dir is byte-identical to
///    it — what the binary links is that output;
/// 3. the binary is at least as new as every such copy — it was linked from
///    them, not from something older.
///
/// Anything short of all three returns `None` and the inputs go through the
/// normal arm: no copy found is "not shown", never "covered".
fn cargo_unit_link_cover(
    build_dir: &Path,
    dep_file: &Path,
    bin_mtime: std::time::SystemTime,
) -> Option<usize> {
    let archive = dep_file.with_extension("a");
    let archive_mtime = fs::metadata(&archive).ok()?.modified().ok()?;
    let inputs = staleness::dep_file_paths(dep_file);
    for input in &inputs {
        let m = fs::metadata(input).ok()?.modified().ok()?;
        if m > archive_mtime {
            return None; // (1) an input moved after cargo's last build
        }
    }
    let name = archive.file_name()?;
    let original = fs::canonicalize(&archive).ok()?;
    let copies: Vec<PathBuf> = linked_archive_copies(build_dir, name, 0)
        .into_iter()
        .filter(|c| fs::canonicalize(c).ok().as_ref() != Some(&original))
        .collect();
    if copies.is_empty() {
        return None;
    }
    let want = staleness::hash_file_content(&archive)?;
    for copy in &copies {
        if staleness::hash_file_content(copy)? != want {
            return None; // (2) the binary links different bytes
        }
        if fs::metadata(copy).ok()?.modified().ok()? > bin_mtime {
            return None; // (3) the copy moved after the link
        }
    }
    Some(inputs.len())
}

/// Copies of a cargo archive named `name` that cmake placed in `build_dir`
/// (e.g. `nano_ros/packages/api/nros-cpp/libnros_cpp.a`). Bounded, and never
/// descends into the cargo target dir — the original lives there, and it is
/// what the copies are compared against.
fn linked_archive_copies(dir: &Path, name: &std::ffi::OsStr, depth: usize) -> Vec<PathBuf> {
    // treewalk-exempt: searches a cmake binary dir for archive copies, which
    // are build output; bounded by depth.
    const MAX_DEPTH: usize = 6;
    let mut found = Vec::new();
    if depth > MAX_DEPTH {
        return found;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let fname = entry.file_name();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue; // `cargo` -> the shared group dir: the originals, not copies
        }
        if ft.is_dir() {
            if matches!(
                fname.to_string_lossy().as_ref(),
                "cargo" | "CMakeFiles" | "corrosion" | "_deps" | ".fingerprint"
            ) {
                continue;
            }
            found.extend(linked_archive_copies(&path, name, depth + 1));
        } else if fname == name {
            found.push(path);
        }
    }
    found
}

/// The per-unit `.d` files cargo left at the top level of each profile dir
/// under a cmake build dir (`<group>/<triple>/<profile>/libnros_c.d`).
///
/// The cargo target dir is a phase-340 group dir — usually a symlink to
/// `build/corrosion-cargo/<platform>/<hash>/` shared by every leaf of the
/// family. Since RFC-0071 D9 each leaf builds its OWN generated image crate in
/// its own folder there, so the walk is scoped to the folders this build's
/// `build.ninja` names ([`CargoScope`], issue 1954); a sibling's `.d` is not
/// this binary's input closure.
///
/// Only the top level of a profile dir is read. `deps/*.d` holds one file per
/// intermediate unit, with paths written RELATIVE to the cargo invocation's
/// cwd — the shape issue 0696 records as resolving against the nextest CWD and
/// flagging the wrong file. The staticlib `.d` beside the `.a` is absolute and
/// is already the union of those units.
fn cargo_unit_dep_files(build_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let scope = CargoScope::of(build_dir);
    for profile in find_cargo_profile_dirs(build_dir, &scope, 0) {
        let Ok(entries) = fs::read_dir(&profile) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("d") && path.is_file() {
                out.push(path);
            }
        }
    }
    out
}

/// issue 1954 — which folders under `<build>/cargo` THIS build writes.
///
/// `<build>/cargo` is a symlink into the phase-340 shared group dir
/// (`nros_share_corrosion_cargo_dir`), shared by every leaf whose feature key
/// matches. Corrosion's `--target-dir` is `<build>/cargo/<ws>_<hash>`, hashed
/// on the WORKSPACE manifest path. Before RFC-0071 D9 that manifest was the
/// repository root for every leaf (`nano-ros_1147c`), so the group held one
/// folder and reading all of it was reading this leaf's own closure. D9 gives
/// each leaf its own generated image crate root, so the group now holds one
/// folder PER LEAF (30 in the FreeRTOS group, measured), and a walk of
/// `<build>/cargo` read every sibling's `.d`. Each of those names the
/// sibling's generated `src/lib.rs`, written when the sibling configured —
/// later in the same fixture pass — so all three FreeRTOS C++ cells read STALE
/// against files their binaries never compile.
///
/// The build answers which folders are its own: every `--target-dir` its
/// `build.ninja` passes that sits directly under `<build>/cargo`. When it
/// names none (no manifest, or a layout this does not recognise) `own` is
/// `None` and everything is admitted — over-broad fails toward STALE, never
/// toward FRESH.
struct CargoScope {
    cargo_dir: PathBuf,
    own: Option<Vec<std::ffi::OsString>>,
}

impl CargoScope {
    fn of(build_dir: &Path) -> Self {
        let cargo_dir = build_dir.join("cargo");
        let own = fs::read_to_string(build_dir.join("build.ninja"))
            .ok()
            .map(|text| ninja_own_cargo_folders(&text, build_dir))
            .filter(|own| !own.is_empty());
        Self { cargo_dir, own }
    }

    /// Whether a walk may enter `path`. Only a path INSIDE `<build>/cargo/`
    /// is ever refused, and only when its first component is a folder some
    /// other build named.
    fn admits(&self, path: &Path) -> bool {
        let Some(own) = &self.own else {
            return true;
        };
        match path.strip_prefix(&self.cargo_dir) {
            Ok(rest) => match rest.components().next() {
                Some(std::path::Component::Normal(first)) => own.iter().any(|o| o == first),
                _ => true,
            },
            Err(_) => true,
        }
    }
}

/// The `<folder>` of every `--target-dir <build>/cargo/<folder>` in a
/// `build.ninja`. A value counts only if its grandparent IS `build_dir`
/// (compared canonically, since the manifest spells the absolute path and the
/// caller may not) — a leaf's FFI glue crate passes `--target-dir
/// <build>/<pkg>/target`, which is outside the shared group and needs no scope.
fn ninja_own_cargo_folders(text: &str, build_dir: &Path) -> Vec<std::ffi::OsString> {
    let Ok(build_canon) = build_dir.canonicalize() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut tokens = text.split_whitespace();
    while let Some(token) = tokens.next() {
        let value = if token == "--target-dir" {
            tokens.next()
        } else {
            token.strip_prefix("--target-dir=")
        };
        let Some(value) = value else { continue };
        let value = Path::new(value.trim_matches('"'));
        let (Some(folder), Some(cargo)) = (value.file_name(), value.parent()) else {
            continue;
        };
        if cargo.file_name().and_then(|n| n.to_str()) != Some("cargo") {
            continue;
        }
        let Some(owner) = cargo.parent().and_then(|b| b.canonicalize().ok()) else {
            continue;
        };
        if owner == build_canon && !out.iter().any(|o| o == folder) {
            out.push(folder.to_os_string());
        }
    }
    out
}

/// Directories that look like a cargo profile output dir — i.e. that contain a
/// `deps/` child. Bounded like [`find_build_script_outputs`], and it does not
/// descend into cargo's own bulk subtrees, so this stays a handful of
/// `read_dir`s rather than a walk of a cmake tree. `scope` keeps it out of
/// sibling leaves' folders in the shared group dir (issue 1954).
fn find_cargo_profile_dirs(dir: &Path, scope: &CargoScope, depth: usize) -> Vec<PathBuf> {
    // treewalk-exempt: searches a build dir for cargo profile dirs, which are
    // build output; bounded by depth and `CargoScope`.
    const MAX_DEPTH: usize = 8;
    let mut found = Vec::new();
    if depth > MAX_DEPTH {
        return found;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    let mut children: Vec<PathBuf> = Vec::new();
    let mut is_profile = false;
    for entry in entries.flatten() {
        let path = entry.path();
        // Stat, not lstat: `build-<rmw>/cargo` is a symlink to the phase-340
        // shared group dir on every cross-compiled leaf (see
        // `find_build_script_outputs`). MAX_DEPTH bounds a symlink cycle.
        if !path.is_dir() || !scope.admits(&path) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "deps" {
            is_profile = true;
            continue;
        }
        // cargo's bulk subtrees and cmake's own: nothing under them is a
        // profile dir, and `.fingerprint` alone is thousands of entries.
        if matches!(
            name.as_ref(),
            ".fingerprint" | "build" | "incremental" | "examples" | "CMakeFiles" | "_deps"
        ) {
            continue;
        }
        children.push(path);
    }
    if is_profile {
        found.push(dir.to_path_buf());
    }
    for child in children {
        found.extend(find_cargo_profile_dirs(&child, scope, depth + 1));
    }
    found
}

/// First path at or under `p` whose mtime is newer than `bin_mtime`.
///
/// No extension filter, deliberately: cargo named this path an input, so what it
/// is matters less than that it changed. A `rerun-if-changed` entry may be a
/// FILE or a DIRECTORY — `nros-platform-api/include` is the latter — and cargo
/// treats a directory as "anything under it".
fn newest_path_after(p: &Path, bin_mtime: std::time::SystemTime) -> Option<PathBuf> {
    // treewalk-exempt: `p` is an input cargo named, and cargo treats a
    // directory input as everything under it.
    let meta = fs::metadata(p).ok()?;
    if meta.is_file() {
        if staleness::note_candidate(p) {
            return None;
        }
        return (meta.modified().ok()? > bin_mtime).then(|| p.to_path_buf());
    }
    if !meta.is_dir() {
        return None;
    }
    for entry in fs::read_dir(p).ok()?.flatten() {
        if let Some(found) = newest_path_after(&entry.path(), bin_mtime) {
            return Some(found);
        }
    }
    None
}

/// Recursively walk `dir` for `.c`/`.h`/`.cpp`/`.hpp` sources and return the
/// first one whose mtime is newer than `bin_mtime`. Bounded to the given tree;
/// reads directory entries + `stat`, never builds. Symlinks are not followed.
///
/// Exempts through [`staleness::note_candidate`], the rule every arm shares.
/// This walk is a SIBLING of `cmake_dep_info_newer_source`'s ninja-deps loop,
/// and the two carrying DIFFERENT exemption subsets is what made every freertos
/// / threadx-linux C and C++ zenoh fixture read STALE against a cbindgen header
/// the other arm was already exempting (issue 0442; issue 0222's cross-family
/// false-stale reached through a new door). A guard narrower than the rule it
/// enforces — issue 0196 — which is why the rule is no longer per-arm.
fn newest_source_after(dir: &Path, bin_mtime: std::time::SystemTime) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let file_type = entry.file_type().ok()?;
        if file_type.is_dir() {
            // A source walk: build output under it is not an input (issue 2422).
            if crate::treewalk::is_build_output_dir(&entry.file_name().to_string_lossy()) {
                continue;
            }
            if let Some(found) = newest_source_after(&path, bin_mtime) {
                return Some(found);
            }
        } else if file_type.is_file() {
            let is_source = matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("c" | "h" | "cpp" | "hpp" | "cc" | "hh")
            );
            if is_source
                && !staleness::note_candidate(&path)
                && let Ok(mtime) = fs::metadata(&path).and_then(|m| m.modified())
                && mtime > bin_mtime
            {
                return Some(path);
            }
        }
    }
    None
}

/// Existence contract PLUS the cmake/ninja detect-only staleness check
/// (issue 0147 / phase-278). C/C++ analog of [`require_prebuilt_binary_fresh`].
pub(crate) fn require_prebuilt_binary_fresh_cmake(binary_path: &Path) -> TestResult<PathBuf> {
    let resolved = require_prebuilt_binary(binary_path)?;
    if std::env::var_os("NROS_SKIP_FIXTURE_CHECK").is_some() {
        return Ok(resolved);
    }
    staleness::begin_probe();
    if let Some(newer) = cmake_dep_info_newer_source(binary_path) {
        return Err(staleness::stale_error(
            "Test fixture",
            binary_path,
            &newer,
            "Run `just build-test-fixtures` first \
             (or set NROS_SKIP_FIXTURE_CHECK=1 if you built it another way).",
        ));
    }
    staleness::record_fresh(binary_path).map_err(TestError::BuildFailed)?;
    // phase-395 W10 — shadow-mode cache observation, OFF unless
    // `NROS_FIXTURE_CACHE_SHADOW` is set. It records; it cannot skip anything,
    // it cannot serve anything, and it cannot fail this resolution.
    crate::fixtures::cache_key::observe_and_record_if_enabled(binary_path);
    Ok(resolved)
}

/// Every cargo staticlib dep-info (`.d`) a Zephyr image links — issue 1794.
///
/// Two roads build the Rust half of a Zephyr image, and they leave the `.d` in
/// different places:
///
/// * zephyr-lang-rust (`rust_cargo_application`, a pure-Rust leaf) writes
///   `<root>/rust/target/<triple>/<profile>/librustapp.d`. Its `build.ninja`
///   names the archive under a `debug/` dir it never writes (measured on
///   `build-rs-talker-zenoh`: `debug/librustapp.a` in the manifest, the file
///   under `nros-fast-release/`), so this road is found by PROFILE, as before.
/// * the cmake road (Corrosion / `nros_cargo_build`) — every C and C++ image,
///   and every GENERATED workspace entry, the mixed one included — writes
///   `<root>/<group>/<triple>/<profile>/lib<crate>.{a,d}`. Only the first road
///   was looked for, so on these images the Rust closure was watched by no
///   `.d` at all: the mixed entry links `rust_heartbeat_pkg` and its probe read
///   `examined 0 input(s)`.
///
/// The cmake road is found by asking the BUILD which archives it links: every
/// `*.a` named in `build.ninja` whose `.d` sits beside it is a cargo unit (a
/// cmake-built C archive has no `.d`). Asking the manifest rather than walking
/// for profile dirs is what keeps a leftover profile — an older `.d` the image
/// no longer links — from reading as an input.
fn zephyr_staticlib_dep_files(build_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let profile = cargo_target_profile_dir();
    if let Ok(entries) = fs::read_dir(build_root.join("rust/target")) {
        for entry in entries.flatten() {
            let cand = entry.path().join(&profile).join("librustapp.d");
            if cand.is_file() {
                out.push(cand);
                break;
            }
        }
    }
    out.extend(ninja_linked_cargo_dep_files(build_root));
    out.sort();
    out.dedup();
    out
}

/// The `.d` beside each archive `build.ninja` names — see
/// [`zephyr_staticlib_dep_files`]. Tokens come as a plain relative path, as
/// `${cmake_ninja_workdir}<rel>`, or inside a link flag
/// (`-Wl,--whole-archive,<abs>`); the path is the text after the last `,`.
fn ninja_linked_cargo_dep_files(build_root: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(build_root.join("build.ninja")) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for token in text.split_whitespace() {
        let token = token.rsplit(',').next().unwrap_or(token);
        let token = token
            .strip_prefix("${cmake_ninja_workdir}")
            .unwrap_or(token);
        if !token.ends_with(".a") {
            continue;
        }
        let archive = if Path::new(token).is_absolute() {
            PathBuf::from(token)
        } else {
            build_root.join(token)
        };
        let dep = archive.with_extension("d");
        if dep.is_file() && !out.contains(&dep) {
            out.push(dep);
        }
    }
    out
}

/// The whole Rust input closure of a Zephyr image, plus the first input newer
/// than it — issue 1794.
///
/// Gathers EVERY input before deciding (issue 0764's rule; the early-return
/// helper truncates its list at the first newer entry). Nothing is counted
/// here: the whole set, exempt inputs included, is handed to
/// [`crate::zephyr::source_dir_stale_input`], which accounts (and exempts) each
/// file exactly once, so an exemption shows on the `probe:` line. Only the
/// "first newer" answer skips an exempt input, by the same shared rule.
fn zephyr_rust_inputs(
    build_root: &Path,
    exe_mtime: std::time::SystemTime,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut newer: Option<PathBuf> = None;
    for dep_file in zephyr_staticlib_dep_files(build_root) {
        for dep_path in staleness::dep_file_paths(&dep_file) {
            if inputs.contains(&dep_path) {
                continue; // `libnros_c.d` and `libnros_cpp.d` overlap heavily
            }
            if newer.is_none()
                && staleness::exempt_probe_input(&dep_path).is_none()
                && let Ok(m) = fs::metadata(&dep_path).and_then(|m| m.modified())
                && m > exe_mtime
            {
                newer = Some(dep_path.clone());
            }
            inputs.push(dep_path);
        }
    }
    (newer, inputs)
}

/// Which leaf a Zephyr image was built FROM — issue 0466.
///
/// A west-built `zephyr.exe` carries no usable back-pointer to its sources: it
/// is linked from a staticlib plus kernel objects into a build root named by
/// COORDINATE (`build-ws-rs-qos-entry-zenoh`), not by path. So the resolver has
/// to say. Every resolver names its leaf, and
/// [`require_prebuilt_binary_fresh_zephyr`] rejects a dir that does not exist
/// rather than quietly watching nothing — a typo here would reinstate exactly
/// the hole this closes.
#[derive(Copy, Clone, Debug)]
pub(crate) struct ZephyrLeafSource<'a> {
    /// Repo-relative leaf dir, e.g. `examples/workspaces/features` (a workspace
    /// whose west application `nros build` generates) or
    /// `examples/workspaces/cpp/src/zephyr_entry` (a hand-written one).
    pub dir: &'a str,
    /// `"c"` / `"cpp"` / `"rust"`; `None` watches every core API crate (the
    /// mixed entry, which links all three).
    pub lang: Option<&'a str>,
    /// RMW token; `None` watches all three backend packages.
    pub rmw: Option<&'a str>,
    /// `;`-separated `-DCONF_FILE` value when the leaf uses one.
    pub conf_files: Option<&'a str>,
}

impl<'a> ZephyrLeafSource<'a> {
    /// The common case: a zenoh leaf of known language, west-default conf files
    /// (`prj.conf` is already in the candidate set).
    pub(crate) fn zenoh(dir: &'a str, lang: &'a str) -> Self {
        Self {
            dir,
            lang: Some(lang),
            rmw: Some("zenoh"),
            conf_files: None,
        }
    }
}

/// Existence contract PLUS a detect-only staleness check for a Zephyr
/// workspace-entry image (issue 0147 / phase-278). `zephyr.exe` is LINKED by
/// west from the cargo staticlib `librustapp.a` + C/kernel objects, so its own
/// `.ninja_deps` does not track the Rust entry/node source; the Rust-source
/// staleness (the dominant drift for these entries — see the phase-276
/// stale-image reruns) lives in the staticlib's `.d`. Compare that `.d`'s deps
/// against the LINKED `zephyr.exe`: a Rust source newer than the image means
/// west never relinked. Reads the staticlib `.d`s + `stat()`; never builds.
/// The `.d`s are one of three input sets (Rust closure, authored leaf sources,
/// recorded configure inputs) compared together, by content, and counted on
/// the `probe:` line (issue 1794).
pub(crate) fn require_prebuilt_binary_fresh_zephyr(
    zephyr_exe: &Path,
    src: ZephyrLeafSource<'_>,
) -> TestResult<PathBuf> {
    // Issue 0713 — the LANE decides first, and it decides ONCE, here.
    //
    // West leaves have manifest rows but their images land in the Zephyr build
    // root rather than under `row_artifact_root`, so `fixtures::lane` cannot
    // attribute them by PATH and its fail-closed arm calls every one in-lane.
    // That arm's justification — "their build is not narrowed either, so
    // nothing is missing" — was true when it was written and stopped being true
    // when phase-350 W1.b narrowed the zephyr BUILD by coordinate. Since then a
    // tier-2 run resolved leaves the build had deliberately skipped and
    // reported a broken promise indistinguishable from a regression: seven of
    // its twelve failures.
    //
    // `get_prebuilt_zephyr_example` already took the coordinate route for its
    // own leaves (issue 0517). Putting the call HERE rather than at the ~14
    // resolvers is the difference between fixing the class and fixing the two
    // sites whose failures happened to be read — the shape CLAUDE.md names
    // (#282's second idiom, #328's ~30 unswept resolvers). It also means a new
    // zephyr resolver gets the narrowing without knowing it exists, the same
    // argument issue 0466 settled one block down for the source-candidate check.
    //
    // An IN-lane coordinate still fails exactly as hard when its image is
    // missing or stale: the skip is keyed on the coordinate, never on absence
    // (issue 0445).
    if let Some(build_name) = crate::fixtures::lane::west_build_name(zephyr_exe) {
        crate::fixtures::lane::require_west_leaf_in_lane(build_name, src.dir)?;
    }

    let resolved = require_prebuilt_binary(zephyr_exe)?;
    if std::env::var_os("NROS_SKIP_FIXTURE_CHECK").is_some() {
        return Ok(resolved);
    }
    staleness::begin_probe();

    // Half 1 — the Rust closure, from the cargo staticlibs' `.d` (issue 1794:
    // EVERY staticlib the image links, on both roads). Watches the real
    // dependency closure (529 entries for a workspace leaf, generated msg
    // crates included), which no hand-written candidate list could enumerate.
    //
    // It no longer returns a verdict of its own. Its inputs join half 2's ONE
    // content-aware comparison: two comparisons would keep two input sets
    // against the one `.nros-srcbaseline` and each would read the other's
    // files as additions. What it keeps is its strictness — an input already
    // newer than the image makes the no-baseline answer STALE, not fresh.
    let build_root = zephyr_exe.parent().and_then(Path::parent);
    let (rust_newer, rust_inputs) = match (
        build_root,
        fs::metadata(zephyr_exe).and_then(|m| m.modified()),
    ) {
        (Some(root), Ok(exe_mtime)) => zephyr_rust_inputs(root, exe_mtime),
        _ => (None, Vec::new()),
    };

    // phase-363 W5 — the configure inputs the build recorded, handed to the
    // content-aware check below rather than judged on mtime here.
    let mut measured_inputs = build_root.map(ninja_configure_deps).unwrap_or_default();
    measured_inputs.extend(rust_inputs);

    // Half 2 — issue 0466. The leaf's own AUTHORED sources: `prj.conf`, the
    // board overlays, `CMakeLists.txt`, `src/`, plus the shared core and RMW
    // crates. Half 1 sees none of them: measured on `build-ws-rs-qos-entry-zenoh`,
    // the leaf's `prj.conf` appears ZERO times in the `.d`, whose only `.conf` is
    // the build's own GENERATED one. That is how a `CONFIG_NROS_ENTITY_MAX_QUERYABLES`
    // bump left every image "fresh" with the old value compiled in, and the qos
    // and lifecycle cells failed with product-level assertions that sent two
    // sessions looking at the product instead of the image (0460, then 0466).
    // For a C or C++ entry there is no `.d` at all, so before this half those
    // images were existence-checked and nothing more.
    let src_dir = crate::project_root().join(src.dir);
    if !src_dir.is_dir() {
        // A resolver naming a dir that does not exist would watch NOTHING and
        // silently reinstate the hole. Fail loudly instead.
        return Err(TestError::BuildFailed(format!(
            "Zephyr fixture {} declares source dir `{}`, which does not exist.\n\
             A `ZephyrLeafSource` must name the leaf the image is built from \
             (issue 0466).",
            zephyr_exe.display(),
            src.dir
        )));
    }
    if let Some(decided_by) = crate::zephyr::source_dir_stale_input(
        &resolved,
        &src_dir,
        src.lang,
        src.rmw,
        src.conf_files,
        &measured_inputs,
        rust_newer.is_none(),
    ) {
        // GitHub #7077 — `newer:` names the input that decided the verdict.
        return Err(staleness::stale_error(
            "Zephyr fixture",
            zephyr_exe,
            rust_newer.as_deref().unwrap_or(&decided_by),
            "Run `just zephyr build-fixtures` first \
             (or set NROS_SKIP_FIXTURE_CHECK=1 if you built it another way).",
        ));
    }

    staleness::record_fresh(zephyr_exe).map_err(TestError::BuildFailed)?;
    Ok(resolved)
}

fn workspace_example_dir(name: &str) -> TestResult<PathBuf> {
    let root = project_root();
    let example_dir = root.join(format!("examples/workspaces/{name}"));
    if !example_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Workspace example directory not found: {}",
            example_dir.display()
        )));
    }
    Ok(example_dir)
}

/// One workspace row of `examples/fixtures.toml`, as the manifest reader
/// renders it: `\x1f`-separated fields, field 4 the hand-written `entry`
/// and field 13 the generated `image`.
///
/// `pub` so a GATE can read the manifest the same way the resolvers do
/// (`rmw_coordinate_truth`, issue 0831). Re-deriving a row by parsing
/// `fixtures.toml` in a second place is the split that issue 0393 spent a
/// wave collapsing.
///
/// Issue 1984 — the manifest is read ONCE per process. This spawned a
/// `python3` per call, and an audit asks once per row (126 rows), serially,
/// before any of its real work starts: 5 s on an idle host, and a large share
/// of a 60 s nextest budget on an I/O-starved runner. `list-workspaces --id X`
/// renders exactly the record the unfiltered listing does (all 126 compared),
/// so the cache changes no answer.
pub fn current_workspace_fixture_record(fixture_id: &str) -> TestResult<String> {
    let records = workspace_fixture_records()
        .as_ref()
        .map_err(|e| TestError::BuildFailed(e.clone()))?;
    let prefix = format!("{fixture_id}\x1f");
    records
        .iter()
        .find(|line| line.starts_with(&prefix))
        .cloned()
        .ok_or_else(|| {
            TestError::BuildFailed(format!(
                "Workspace fixture {fixture_id:?} is not declared in examples/fixtures.toml"
            ))
        })
}

/// Phase-535 W2 — every `[[workspace_fixture]]` row that builds a generated
/// image, as `(id, dir, bringup, image)`, from the same cached records the
/// resolvers read.
pub fn workspace_fixture_images() -> Vec<(String, String, String, String)> {
    let Ok(records) = workspace_fixture_records().as_ref() else {
        return Vec::new();
    };
    records
        .iter()
        .filter_map(|r| {
            let f: Vec<&str> = r.split('\x1f').collect();
            let image = f.get(13).filter(|s| !s.is_empty())?;
            Some((
                f[0].to_owned(),
                f.get(2)?.trim_end_matches('/').to_owned(),
                f.get(3)?.trim_end_matches('/').to_owned(),
                (*image).to_owned(),
            ))
        })
        .collect()
}

/// Phase-535 W2 — the one `[[workspace_fixture]]` row that builds `image` of
/// `bringup` in workspace `dir` (`fixtures::workspace_image::row_id`). Zero or
/// several rows is an error naming the image: a resolver must never pick one.
pub fn workspace_fixture_id_for_image(dir: &str, bringup: &str, image: &str) -> TestResult<String> {
    let records = workspace_fixture_records()
        .as_ref()
        .map_err(|e| TestError::BuildFailed(e.clone()))?;
    let hits: Vec<&str> = records
        .iter()
        .filter_map(|r| {
            let f: Vec<&str> = r.split('\x1f').collect();
            (f.get(2).map(|d| d.trim_end_matches('/')) == Some(dir.trim_end_matches('/'))
                && f.get(3).map(|b| b.trim_end_matches('/')) == Some(bringup.trim_end_matches('/'))
                && f.get(13) == Some(&image))
            .then_some(f[0])
        })
        .collect();
    match hits.as_slice() {
        [one] => Ok((*one).to_owned()),
        [] => Err(TestError::BuildFailed(format!(
            "no [[workspace_fixture]] row builds {dir} {bringup} image {image:?} — \
             add the image row to examples/fixtures.toml (phase-535)"
        ))),
        many => Err(TestError::BuildFailed(format!(
            "{} rows build {dir} {bringup} image {image:?}: {many:?} — one image, one row",
            many.len()
        ))),
    }
}

/// Every workspace row's record, read once (issue 1984). A failure is kept
/// too, so each caller reports the same cause rather than re-running it.
fn workspace_fixture_records() -> &'static Result<Vec<String>, String> {
    static RECORDS: std::sync::OnceLock<Result<Vec<String>, String>> = std::sync::OnceLock::new();
    RECORDS.get_or_init(|| {
        let root = project_root();
        // No `--platform` filter: workspace cmake fixtures span platforms (native +
        // the phase-263 C2a embedded threadx-linux row), and a cmake record is NOT
        // platform-prefixed (only rust cargo records are), so listing all platforms and
        // matching by the unique id prefix resolves any of them with a stable signature.
        let output = Command::new("python3")
            .arg(root.join("scripts/build/fixtures-manifest.py"))
            .arg("list-workspaces")
            .current_dir(&root)
            .output()
            .map_err(|e| format!("Failed to run workspace fixture manifest: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "Failed to read workspace fixture manifest:\n{}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(ToOwned::to_owned)
            .collect())
    })
}

fn current_workspace_fixture_signature(fixture_id: &str) -> TestResult<String> {
    let root = project_root();
    let record = current_workspace_fixture_record(fixture_id)?;
    let output = Command::new("bash")
        .arg(root.join("scripts/build/workspace-fixture-signature.sh"))
        .arg(&record)
        .current_dir(&root)
        .output()
        .map_err(|e| {
            TestError::BuildFailed(format!("Failed to run workspace fixture signature: {e}"))
        })?;

    if !output.status.success() {
        return Err(TestError::BuildFailed(format!(
            "Failed to compute workspace fixture signature:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

/// Is a workspace row's build on disk the build of THIS checkout? The content
/// check `require_prebuilt_workspace_binary` applies before a resolver hands a
/// binary out: the row's `.inputsig` stamp against the signature its record
/// derives now. `Ok(true)` fresh, `Ok(false)` no stamp (never built here),
/// `Err` names a STALE row.
///
/// For a test that AUDITS rows (walks `manifest_rows()` and reads whatever was
/// built) instead of resolving one. Issue 2940: `rmw_coordinate_truth` located
/// binaries by path alone, so on the tier-2 runner's persistent tree it ran
/// `workspace-features-mixed-params` as an earlier run had built it, before
/// phase-581 W6's renames: a museum binary in run-matrix 45351389552.
pub fn workspace_row_build_is_current(fixture_id: &str) -> TestResult<bool> {
    let stamp = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?
        .join(workspace_fixture_stamp_name(fixture_id));
    let Ok(actual) = fs::read_to_string(&stamp) else {
        return Ok(false);
    };
    let expected = current_workspace_fixture_signature(fixture_id)?;
    if actual.trim_end() == expected {
        Ok(true)
    } else {
        Err(stale_workspace_row(fixture_id, &stamp))
    }
}

/// [`workspace_row_build_is_current`] for many rows at once: one
/// `workspace-fixture-signature.sh --batch` run, which computes what the rows
/// share (the tool fingerprints, each workspace dir's source manifest) once
/// and prints the same signature per row as the one-row form.
///
/// Release blocker B39: an audit over every in-lane row called the one-row
/// form per row, a bash run of ~0.2 s each. The tier2-nightly lane audits
/// ~400 rows, so `rmw_coordinate_truth` spent its 60 s computing signatures.
/// Measured over all 513 workspace rows: 102.7 s one at a time, 4.0 s
/// batched, identical output.
///
/// Per id, in order: `Ok(true)` fresh, `Ok(false)` no stamp (never built
/// here), `Err` names a STALE row.
pub fn workspace_rows_build_are_current(fixture_ids: &[&str]) -> TestResult<Vec<TestResult<bool>>> {
    // Only rows with a stamp need a signature.
    let mut stamps: Vec<Option<(PathBuf, String)>> = Vec::with_capacity(fixture_ids.len());
    let mut wanted: Vec<String> = Vec::new();
    for id in fixture_ids {
        let stamp = crate::fixtures::groups::workspace_artifact_dir(id)?
            .join(workspace_fixture_stamp_name(id));
        match fs::read_to_string(&stamp) {
            Ok(actual) => {
                wanted.push(current_workspace_fixture_record(id)?);
                stamps.push(Some((stamp, actual)));
            }
            Err(_) => stamps.push(None),
        }
    }
    let signatures = workspace_fixture_signatures(&wanted)?;
    Ok(fixture_ids
        .iter()
        .zip(stamps)
        .map(|(id, stamp)| {
            let Some((stamp, actual)) = stamp else {
                return Ok(false);
            };
            let expected = signatures.get(*id).ok_or_else(|| {
                TestError::BuildFailed(format!("no workspace fixture signature for {id}"))
            })?;
            if actual.trim_end() == expected {
                Ok(true)
            } else {
                Err(stale_workspace_row(id, &stamp))
            }
        })
        .collect())
}

/// The STALE verdict for a workspace row, naming the command that rebuilds
/// that one row. GitHub #7668: the message used to name `just linux
/// build-workspace-fixtures` for every row, which builds none of the
/// threadx, nuttx, freertos or baremetal rows a stale stamp can belong to.
fn stale_workspace_row(fixture_id: &str, stamp: &Path) -> TestError {
    TestError::BuildFailed(format!(
        "Workspace fixture {fixture_id} is stale: {} records a build of other \
         inputs than this checkout's. Rebuild it (`{}`).",
        stamp.display(),
        workspace_row_rebuild_command(fixture_id)
    ))
}

/// The command that rebuilds ONE workspace row: the row's own platform and
/// language, narrowed to its id. Only rows this script builds write the
/// `.inputsig` stamp a stale verdict reads (the Zephyr west rows do not), so
/// this is the builder for every row such a verdict can name.
fn workspace_row_rebuild_command(fixture_id: &str) -> String {
    match crate::fixtures::lane::manifest_rows()
        .iter()
        .find(|row| row.kind == "workspace_fixture" && row.id == fixture_id)
    {
        Some(row) => format!(
            "scripts/build/workspace-fixtures-build.sh {} {} --id {fixture_id}",
            row.coord.0, row.coord.1
        ),
        None => {
            format!("scripts/build/workspace-fixtures-build.sh <platform> <lang> --id {fixture_id}")
        }
    }
}

/// `id -> signature` for each manifest record, from one `--batch` run.
fn workspace_fixture_signatures(
    records: &[String],
) -> TestResult<std::collections::HashMap<String, String>> {
    use std::io::Write as _;
    if records.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let root = project_root();
    let mut child = Command::new("bash")
        .arg(root.join("scripts/build/workspace-fixture-signature.sh"))
        .arg("--batch")
        .current_dir(&root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            TestError::BuildFailed(format!("Failed to run workspace fixture signature: {e}"))
        })?;
    {
        let mut stdin = child.stdin.take().expect("piped stdin");
        for r in records {
            writeln!(stdin, "{r}").map_err(|e| {
                TestError::BuildFailed(format!("Failed to feed workspace fixture records: {e}"))
            })?;
        }
    }
    let output = child.wait_with_output().map_err(|e| {
        TestError::BuildFailed(format!("Failed to run workspace fixture signature: {e}"))
    })?;
    if !output.status.success() {
        return Err(TestError::BuildFailed(format!(
            "Failed to compute workspace fixture signatures:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(id, sig)| (id.to_owned(), sig.to_owned()))
        .collect())
}

fn require_prebuilt_workspace_binary(
    fixture_id: &str,
    binary_path: &Path,
    stamp_path: &Path,
) -> TestResult<PathBuf> {
    // phase-340 W3 — attributed by `id` rather than by path: both workspace
    // resolvers already take the manifest row's id, and several rows share one
    // `dir`, so `id` is the exact key where a path prefix would be ambiguous.
    crate::fixtures::lane::require_workspace_in_lane(fixture_id)?;
    // The FreeRTOS-QEMU and NuttX carve-out (issue 0608's class), applied at
    // the workspace chokepoint as `require_prebuilt_row_binary_in` applies it
    // for group rows. Every workspace resolver builds its path from
    // `cargo_target_profile_dir()`, the AMBIENT profile, while `nros build`
    // writes a FreeRTOS image at `nros-minsizerel`: nightly 43808375964 found
    // `freertos_realtime_entry` reported MISSING under `nros-relwithdebinfo`
    // with the build's own `artifact:` line naming `nros-minsizerel`.
    let at_profile = crate::fixtures::lane::attribute_workspace_id(fixture_id)
        .map(|row| path_at_platform_profile(&row.coord.0, binary_path));
    let binary_path = at_profile.as_deref().unwrap_or(binary_path);
    if !binary_path.exists() {
        // issue 1129 / phase-450 W1 — the same verdict the binary/row resolvers
        // give. This branch used to return a bare `Err`, with no `.build-failed`
        // marker check, no ~~`NROS_FIXTURES_OPTIONAL`~~ skip and no
        // `gate_promised_fixtures()` panic — so on a GATED run every workspace
        // call site laundered it into `[SKIPPED] … not built` and the lane
        // greened having run nothing. 21 of the tree's 61 laundering sites
        // resolve through here.
        return absent_fixture_verdict(binary_path, "just linux build-workspace-fixtures");
    }

    let expected = current_workspace_fixture_signature(fixture_id)?;
    let actual = fs::read_to_string(stamp_path).map_err(|e| {
        // The stamp is ABSENT, so this workspace fixture was never built —
        // the not-built case, not a build failure. The MISMATCH below stays
        // `BuildFailed`: a stale fixture must never launder into a skip.
        TestError::FixtureNotBuilt(format!(
            "Workspace fixture stamp missing for {fixture_id}: {} ({e})\n\
             Run `just linux build-workspace-fixtures` first.",
            stamp_path.display()
        ))
    })?;
    if actual.trim_end() != expected {
        return Err(TestError::BuildFailed(format!(
            "Workspace fixture {fixture_id} is stale: {}\n\
             Run `just linux build-workspace-fixtures` first.",
            stamp_path.display()
        )));
    }

    Ok(binary_path.to_path_buf())
}

/// A GENERATED row's binary name is DERIVED — `<image>_entry`, the target
/// `nros build` emits — so a resolver that names anything else is wrong, and
/// wrong in the expensive direction: the binary is simply "not there", which is
/// indistinguishable from an absent toolchain, so the cell SKIPS and the lane
/// stays green over a coordinate that never ran (issue 0411).
///
/// The sibling check inside [`build_workspace_cmake_entry_in`] covers a
/// HAND-WRITTEN row by comparing against the manifest's `entry` field. That
/// field is empty by construction for a generated row, so this is the same
/// guard reading the field that does carry the answer — one helper on both
/// resolvers rather than a second spelling of the rule.
///
/// Written after getting it wrong: migrating `safety` (phase-383 W10.a) renamed
/// four resolvers to the bare image name. It built clean and would have skipped
/// all four cells forever.
fn assert_generated_entry_name(fixture_id: &str, binary_name: &str) -> TestResult<()> {
    let Ok(record) = current_workspace_fixture_record(fixture_id) else {
        return Ok(());
    };
    let fields: Vec<&str> = record.split('\x1f').collect();
    let Some(image) = fields.get(13).filter(|f| !f.is_empty()) else {
        return Ok(());
    };
    // The builder's own rule (`-`, `.`, `/` become `_`), never a second
    // spelling: `rv-virt-threadx` builds `rv_virt_threadx_entry`.
    let want = nros_orchestration_ir::entry_names::entry_package_name(image);
    if want == binary_name {
        return Ok(());
    }
    Err(TestError::BuildFailed(format!(
        "fixture {fixture_id:?} resolves entry {binary_name:?} but its row declares \
         image {image:?}, whose generated target is {want:?} — examples/fixtures.toml \
         is the SSoT, and a resolver naming a different binary reports the fixture as \
         'not built' forever (issue 0411)"
    )))
}

/// Resolve a prebuilt Rust workspace Entry pkg binary.
///
/// The workspace fixture build step owns `nros sync`,
/// `nros codegen-system`, and the Cargo build. Tests only require the
/// resulting binary from the deterministic fixture target dir.
pub fn build_workspace_rust_entry(
    fixture_id: &str,
    workspace: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    assert_generated_entry_name(fixture_id, binary_name)?;
    // Kept for its existence check and its error message; the PATH now comes
    // from the row (issue 0517).
    workspace_example_dir(workspace)?;
    // issue 0517 — the row says where its artifacts land (`row_artifact_root`),
    // reached by the `id` this function already takes. `target-fixtures` was the
    // row's identity spelt as a directory.
    let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
    let binary_path = target_dir.join(format!("{}/{}", cargo_target_profile_dir(), binary_name));
    require_prebuilt_workspace_binary(
        fixture_id,
        &binary_path,
        &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
    )
}

/// [`build_workspace_rust_entry`] for a workspace that is not under
/// `examples/workspaces/` (a test-only workspace under
/// `packages/testing/nros-tests/fixtures/`), resolved from its row alone — the
/// cargo sibling of [`build_workspace_cmake_generated_entry`].
pub fn build_workspace_rust_generated_entry(
    fixture_id: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    assert_generated_entry_name(fixture_id, binary_name)?;
    let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
    let binary_path = target_dir.join(format!("{}/{}", cargo_target_profile_dir(), binary_name));
    require_prebuilt_workspace_binary(
        fixture_id,
        &binary_path,
        &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
    )
}

/// RFC-0071 D16 (phase-545 W3) — the `out-of-tree-rmw` fixture's image: a
/// talker on the workspace-provided RMW backend `acme`, row
/// `workspace-out-of-tree-rmw`.
pub fn build_native_out_of_tree_rmw_entry() -> TestResult<PathBuf> {
    build_workspace_rust_generated_entry("workspace-out-of-tree-rmw", "linux_entry")
}

/// [`build_workspace_rust_entry`] for a CROSS row: the row's `target` triple
/// sits between the target dir and the profile, as cargo lays it out.
pub fn build_workspace_rust_cross_entry(
    fixture_id: &str,
    triple: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    assert_generated_entry_name(fixture_id, binary_name)?;
    let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
    // phase-535 W5 — the row's PLATFORM profile, the same rule leaf rows
    // resolve by (`row_profile_dir`): NuttX builds at its carve-out
    // (`nros_cargo_platform_profile nuttx`, the 177.8.c miscompile dodge), so
    // the ambient profile names a directory nothing writes.
    let profile = crate::fixtures::lane::attribute_workspace_id(fixture_id)
        .and_then(|row| nros_cargo_profile::platform_profile(&row.coord.0))
        .map(nros_cargo_profile::target_dir)
        .unwrap_or_else(cargo_target_profile_dir);
    let binary_path = target_dir.join(format!("{triple}/{profile}/{binary_name}"));
    require_prebuilt_workspace_binary(
        fixture_id,
        &binary_path,
        &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
    )
}

/// Resolve a prebuilt CMake workspace Entry pkg binary.
///
/// The workspace fixture build step owns `nros sync`,
/// `nros codegen-system`, and the CMake configure/build. Tests only
/// require the resulting binary from the deterministic fixture build dir.
pub fn build_workspace_cmake_entry(
    fixture_id: &str,
    workspace: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    build_workspace_cmake_entry_in(
        fixture_id,
        workspace,
        "build-workspace-fixtures",
        binary_name,
    )
}

/// Like [`build_workspace_cmake_entry`] but for a fixture configured into a
/// NON-default `build_subdir`. A CMake workspace builds as ONE platform per
/// configure (one board per `CMakeCache.txt`), so an embedded fixture
/// (phase-263 C2a — threadx-linux) cannot share the posix
/// `build-workspace-fixtures` dir; its row sets a distinct `build_subdir` and
/// this resolver consumes the prebuilt binary from there.
pub fn build_workspace_cmake_entry_in(
    fixture_id: &str,
    workspace: &str,
    build_subdir: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    // The manifest already says which entry this fixture builds, so a
    // `binary_name` that disagrees with it can only be wrong — and it fails in
    // the most expensive way: the binary is simply "not there", which is
    // indistinguishable from an absent toolchain, so the cell SKIPS and the
    // lane stays green over a coordinate that never ran (issue 0411, the 0350
    // class). phase-331 W2b renamed entries to the platform vocabulary and this
    // resolver kept the `native_`-prefixed `threadx_entry` for months.
    //
    // Checked here rather than at the one call site that drifted: the argument
    // exists in ~20 places and any of them can go stale the same way.
    if let Ok(record) = current_workspace_fixture_record(fixture_id) {
        let fields: Vec<&str> = record.split('\x1f').collect();
        if let Some(declared) = fields.get(4)
            && !declared.is_empty()
            && *declared != binary_name
        {
            return Err(TestError::BuildFailed(format!(
                "fixture {fixture_id:?} resolves entry {binary_name:?} but \
                 examples/fixtures.toml declares {declared:?} — the manifest is the SSoT; \
                 a resolver that names a different entry reports the fixture as \
                 'not built' forever (issue 0411)"
            )));
        }
    }
    assert_generated_entry_name(fixture_id, binary_name)?;
    // Kept for its existence check and its error message; the PATH now comes
    // from the row (issue 0517).
    workspace_example_dir(workspace)?;
    // issue 0517 — derived from the row, with the caller's `build_subdir` kept as
    // an ASSERTION rather than as the source of truth. Same reasoning as the
    // entry-name check above: the argument exists in ~20 places and any of them
    // can drift, and the failure mode is the expensive one — the binary is simply
    // "not there", which reads as an absent toolchain and SKIPS.
    let build_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
    // A MIGRATED row (phase-383 W10.a) builds through `nros build` into
    // `build/<coord>/cmake`, a path the caller has no business restating: the
    // coordinate is derived from the image's board and RMW, so the literal
    // would be a fourth place for one fact to drift. The manifest is the SSoT
    // this assertion exists to defend — for a generated row it IS the answer,
    // so there is nothing to cross-check it against.
    let generated = current_workspace_fixture_record(fixture_id)
        .ok()
        .and_then(|r| r.split('\x1f').nth(13).map(|f| !f.is_empty()))
        .unwrap_or(false);
    if !generated && !build_dir.ends_with(build_subdir) {
        return Err(TestError::BuildFailed(format!(
            "fixture {fixture_id:?} resolves build dir {build_dir:?} but the caller \
             passed build_subdir {build_subdir:?} — examples/fixtures.toml is the SSoT \
             for where a workspace fixture builds (issue 0517)"
        )));
    }
    // A GENERATED entry lands at the TOP of the cmake binary dir; a
    // hand-written one is a subdirectory package and lands under
    // `src/<entry>/`. Decided from the manifest row (its `image` field), not
    // from probing both, because "try one then the other" is how a fixture that
    // was never built reads as one that moved — and the failure is the
    // expensive one this function already guards against twice above: a binary
    // that is simply "not there" SKIPS the cell and leaves the lane green over
    // a coordinate that never ran (issue 0411).
    let binary_path = if generated {
        build_dir.join(binary_name)
    } else {
        build_dir.join(format!("src/{binary_name}/{binary_name}"))
    };
    require_prebuilt_workspace_binary(
        fixture_id,
        &binary_path,
        &build_dir.join(workspace_fixture_stamp_name(fixture_id)),
    )
}

/// phase-481 W4 — a GENERATED workspace cmake entry resolved from its row
/// alone, for a workspace that is not under `examples/workspaces/` (a test-only
/// workspace under `packages/testing/nros-tests/fixtures/`). The build dir is
/// the row's (`build_subdir`, which the manifest derives from the CLI's own
/// `cmake_coordinate`, held to it by
/// `the_build_dir_query_is_the_planners_derivation`), and a generated entry
/// lands at its top.
pub fn build_workspace_cmake_generated_entry(
    fixture_id: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    assert_generated_entry_name(fixture_id, binary_name)?;
    let build_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
    require_prebuilt_workspace_binary(
        fixture_id,
        &build_dir.join(binary_name),
        &build_dir.join(workspace_fixture_stamp_name(fixture_id)),
    )
}

/// Native Rust workspace Entry pkg fixture.
pub fn build_native_workspace_rust_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry("workspace-rust-native", "rust", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// Issue 1269 — the SAME `examples/workspaces/rust` image as
/// [`build_native_workspace_rust_entry`] (default launch, talker + listener),
/// built on CycloneDDS: `[image.linux_cyclonedds]`, row
/// `workspace-rust-native-cyclonedds`. The multi-node graph test runs both, so
/// the node set `ros2 node list` shows is compared across RMWs on one image.
pub fn build_native_workspace_rust_cyclonedds_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_CYCLONEDDS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-cyclonedds",
                "rust",
                "linux_cyclonedds_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Issue 1292 — the SAME image again, on XRCE: `[image.linux_xrce]`, row
/// `workspace-rust-native-xrce`. The third RMW of the multi-node graph test.
pub fn build_native_workspace_rust_xrce_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_XRCE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry("workspace-rust-native-xrce", "rust", "linux_xrce_entry")
        })
        .map(|p| p.as_path())
}

/// Issue 1722 — the `features` param_talker on XRCE, with 25 declared integer
/// parameters (35-byte names): `[image.linux_rust_params_xrce]`, row
/// `workspace-features-rust-params-xrce`.
pub fn build_native_workspace_rust_params_xrce_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_PARAMS_XRCE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-features-rust-params-xrce",
                "features",
                "linux_rust_params_xrce_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 264 W4c — the parameterised native Rust workspace Entry pkg fixture
/// (`features`, built via the pure-cargo `nros::main!` path).
pub fn build_native_workspace_rust_params_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_PARAMS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-features-rust-params",
                "features",
                "linux_rust_params_entry",
            )
        })
        .map(|p| p.as_path())
}

/// issue 0052 / 0303 / 0304 — the QoS workspace Entry pkg on native
/// (`features`). Its committed model overrides the talker publisher's
/// reliability to `best_effort`, which the node's code never asks for.
pub fn build_native_workspace_rust_qos_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_QOS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-features-rust-qos",
                "features",
                "linux_rust_qos_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-307 W6 lane 2 (issue 0257) — the executor-sizing showcase Entry
/// (`sizing`). Its node registers six timers the SystemModel cannot
/// count; the entry only links if `nros::main!` read the source-metadata
/// sidecar and derived a table bigger than the four-slot default.
pub fn build_native_workspace_rust_sizing_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_SIZING_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry("workspace-rust-native-sizing", "sizing", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// phase-267 W-B — the declarative cross-RMW bridge Entry (`bridge-cyclonedds`,
/// cached). Config-driven pure-cargo `nros::main!` + `run_from_config_str`; the
/// entry links zenoh ingress + cyclonedds egress. Gated on the cyclonedds
/// submodule (the build compiles vendored C++ Cyclone), so the fixture is absent
/// when Cyclone isn't provisioned — callers fail as an unmet precondition.
pub fn build_native_workspace_rust_bridge_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_BRIDGE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-bridge",
                "bridge-cyclonedds",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-267 (xrce variant) — the declarative `zenoh↔xrce` bridge Entry
/// (`bridge-xrce`, cached). Config-driven pure-cargo `nros::main!`; links
/// zenoh + xrce backends (no cyclonedds submodule gate). The runtime e2e needs a
/// Micro-XRCE-DDS Agent (`XrceAgent`).
pub fn build_native_workspace_rust_bridge_xrce_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_BRIDGE_XRCE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-bridge-xrce",
                "bridge-xrce",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (Track D) — the server half of the cross-process AddTwoInts
/// service demo (cached). Pure-cargo `nros::main!` booting `add_server` alone.
pub fn build_native_workspace_rust_service_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_SERVICE_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-service-server",
                "rust",
                "linux_service_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (Track D) — the client half of the cross-process AddTwoInts
/// service demo (cached). `add_client` calls the server entry once and prints the
/// server-computed sum; the `roundtrip_xprocess_e2e` native_rust_service cell asserts it.
pub fn build_native_workspace_rust_service_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_SERVICE_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-service-client",
                "rust",
                "linux_service_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// issue 0096 (regression guard) — the in-process service entry (cached). Boots
/// `add_server` AND `add_client` in ONE process/session; `add_client` calls `add_server`
/// on the SAME executor and prints the sum. Two nodes stay under the
/// default `MAX_CBS = 4`, so it shares `target-fixtures` via the standard builder.
/// `service_roundtrip_inprocess_e2e` asserts the same-session round-trip's result line.
pub fn build_native_workspace_rust_service_inprocess_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_SERVICE_INPROCESS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-service-inprocess",
                "rust",
                "linux_service_inprocess_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7614 — the lone peer session (cached): talker, listener, `add_server`
/// and `add_client` on ONE zenoh session in peer mode, built with the multicast
/// transport its image's `[knobs.zenoh]` states. `peer_session_loopback_e2e` runs
/// it with no router and no peer.
pub fn build_native_workspace_rust_peer_loopback_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_PEER_LOOPBACK_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-peer-loopback",
                "rust",
                "linux_peer_loopback_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7695.
/// The `local-rmw-image` bin's host image, row `local-rmw-image`: one node
/// on the local-only backend publishing to and calling itself (cached).
/// `local_rmw_image_e2e` runs it.
pub fn build_local_rmw_image() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    BIN.get_or_try_init(|| {
        let dir = "packages/testing/nros-tests/bins/local-rmw-image";
        crate::fixtures::migrated_leaf::select(
            dir,
            "local",
            crate::fixtures::migrated_leaf::LeafVariant::Image("linux"),
        )
        .unwrap_or_else(|| Err(not_migrated(dir)))
        .and_then(|row| resolve_workspace_row_entry(&row, None))
    })
    .map(|p| p.as_path())
}

// GitHub #7749.
/// The weakly-hard timer image (cached): `wh`, whose contract tolerates one
/// missed deadline in four jobs, with the miss window `nros::main!` bakes from
/// the model. `miss_window_e2e` asserts its report.
pub fn build_native_workspace_rust_miss_window_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_MISS_WINDOW_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-miss-window",
                "rust",
                "linux_miss_window_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7749.
/// The weakly-hard timer image as a C++ component (cached): the miss window
/// the generated C++ entry bakes from the model. `miss_window_e2e` asserts
/// its report.
pub fn build_native_workspace_cpp_miss_window_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_MISS_WINDOW_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-miss-window",
                "violation-cpp",
                "linux_miss_window_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7749.
/// The weakly-hard timer image as a typed C component (cached): the miss
/// window the generated C entry bakes from the model.
pub fn build_native_workspace_c_miss_window_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_MISS_WINDOW_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-miss-window",
                "c",
                "linux_miss_window_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (Track D) — the server half of the cross-process Fibonacci action
/// demo (cached). Pure-cargo `nros::main!` booting `fibonacci_server` alone.
pub fn build_native_workspace_rust_action_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_ACTION_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-action-server",
                "rust",
                "linux_action_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (Track D) — the client half of the cross-process Fibonacci action
/// demo (cached). The tutorial client: sends one goal and prints the feedback and the
/// result, which the `roundtrip_xprocess_e2e` native_rust_action cell asserts.
pub fn build_native_workspace_rust_action_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_ACTION_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-action-client",
                "rust",
                "linux_action_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A3 (Track D) — the managed (lifecycle) workspace Entry (cached). The
/// entry bakes `lifecycle-services` + declares `[lifecycle] autostart = "active"`, so
/// `nros::main!` registers the 5 REP-2002 services and drives Configure→Activate at
/// boot; `workspace_features_e2e` (linux_rust_lifecycle) asserts the node reaches `active` via `ros2 lifecycle`.
pub fn build_native_workspace_rust_lifecycle_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_LIFECYCLE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-features-rust-lifecycle",
                "features",
                "linux_rust_lifecycle_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B2 (Track D) — the real-time 2-sched-task workspace Entry (cached). The
/// `run_sched_tasks` multi-sched-task entry schedules a high-sched-task `/ctrl` node (10 ms) and a
/// low-sched-task `/telem` node (100 ms); `realtime_sched_tasks_e2e` asserts both are scheduled.
pub fn build_native_workspace_rust_realtime_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-realtime",
                "realtime-rust",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Issue 1733 — the native DERIVED-sched-task Rust realtime entry (cached):
/// `realtime-rust`'s `derived_bringup`, `[image.linux_derived]`, whose two
/// sched tasks `nros::main!` derives from the contract rather than reads.
pub fn build_native_workspace_rust_realtime_derived_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_REALTIME_DERIVED_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-realtime-derived",
                "realtime-rust",
                "linux_derived_entry",
            )
        })
        .map(|p| p.as_path())
}

/// RFC-0154 D9 (GitHub #6656) -- the chain-merges workspace's
/// `merges_bringup`, `[image.linux]`: every merge case and two unrelated
/// chains on one core.
pub fn build_native_workspace_rust_chain_merges_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_CHAIN_MERGES_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-chain-merges",
                "chain-merges",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// RFC-0154 D6 (GitHub #6656) -- the same nodes from `reserved_bringup`,
/// `[image.linux_reserved]`, each chain inside a reservation.
pub fn build_native_workspace_rust_chain_merges_reserved_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_CHAIN_MERGES_RESERVED_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-chain-merges-reserved",
                "chain-merges",
                "linux_reserved_entry",
            )
        })
        .map(|p| p.as_path())
}

// RFC-0154 D1 (GitHub #7155).
/// The bounded-chain acceptance workspace's `bounded_bringup`, `[image.zenoh]`:
/// built so its probe states the executors' facts the analysis reads.
pub fn build_native_workspace_rust_bounded_chain_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_BOUNDED_CHAIN_ENTRY_BINARY
        .get_or_try_init(|| {
            // Not under `examples/workspaces/`: resolved from its row alone.
            build_workspace_rust_generated_entry(
                "workspace-rust-native-bounded-chain",
                "zenoh_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-306 W4 (issue 0255) — the remap/private-name native Rust workspace
/// Entry pkg fixture (`features`, cached; pure-cargo
/// `nros::main!(model = …)`). The model namespaces the node under `/island`
/// and remaps its PRIVATE `~/out` to `/remapped_out` — the wire-name proof
/// lane consumed by `workspace_features_e2e` (linux_rust_remap).
pub fn build_native_workspace_rust_remap_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_REMAP_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-features-rust-remap",
                "features",
                "linux_rust_remap_entry",
            )
        })
        .map(|p| p.as_path())
}

/// RFC-0065 D5 amendment (issue 1511) — the `features` image that declares
/// `before_boot` (cached), consumed by `workspace_features_e2e`
/// (linux_rust_before_boot).
pub fn build_native_workspace_rust_before_boot_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_BEFORE_BOOT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-features-rust-before-boot",
                "features",
                "linux_rust_before_boot_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B1 (Track D) — the talker half of the cross-process E2E-safety demo
/// (cached). Bakes `safety-e2e`, so its /chatter publishes carry a backend CRC.
pub fn build_native_workspace_rust_safety_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_SAFETY_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-safety-rust-talker",
                "safety",
                "linux_rust_safety_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B1 (Track D) — the listener half of the cross-process E2E-safety demo
/// (cached). Validates the CRC and republishes the validated count on `/safe_ok`,
/// which `workspace_features_e2e` (native_rust_safety) asserts.
pub fn build_native_workspace_rust_safety_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_SAFETY_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-safety-rust-listener",
                "safety",
                "linux_rust_safety_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7573.
/// The safety workspace's `linux_deadline` image (cached): its contract's
/// requested deadline on `/chatter` releases a reaction, which the image keeps
/// with no registration in the node's code.
pub fn build_native_workspace_rust_deadline_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_DEADLINE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-safety-rust-deadline",
                "safety",
                "linux_deadline_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 211.F — `robot1` per-host entry (talker) from `multihost.launch.xml`.
pub fn build_native_workspace_rust_entry_robot1() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_ENTRY_ROBOT1_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-robot1",
                "rust",
                // phase-383 W9.b — GENERATED entry: the row names `[image.linux_robot1]`
                // and the package name is derived (`<image>_entry`), so this is
                // `linux_robot1_entry`, not the pre-migration ~~`native_entry_robot1`~~.
                "linux_robot1_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 211.F — `robot2` per-host entry (listener) from `multihost.launch.xml`.
pub fn build_native_workspace_rust_entry_robot2() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_RUST_ENTRY_ROBOT2_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_entry(
                "workspace-rust-native-robot2",
                "rust",
                // phase-383 W9.b — see robot1 above.
                "linux_robot2_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Native C workspace Entry pkg fixture.
pub fn build_native_workspace_c_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_ENTRY_BINARY
        .get_or_try_init(|| build_workspace_cmake_entry("workspace-c-native", "c", "linux_entry"))
        .map(|p| p.as_path())
}

/// Phase 269 W1 — the parameterised C workspace Entry pkg fixture (`features`).
/// Reads live `publish_period_ms` via `nros_cpp_get_param_integer`; consumed by
/// tests/cpp_c_param_live_read_e2e.rs.
pub fn build_native_workspace_c_params_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_PARAMS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-c-params",
                "features",
                "linux_c_params_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W2 — the managed-node (lifecycle) C workspace Entry pkg fixture (`features`).
/// Boots the talker node to `active` via `nros_cpp_lifecycle_register_node`; consumed by
/// tests/workspace_features_e2e.rs.
pub fn build_native_workspace_c_lifecycle_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_LIFECYCLE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-c-lifecycle",
                "features",
                "linux_c_lifecycle_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W3 — the talker half of the cross-process E2E-safety C demo (`safety`).
/// Publishes CRC-annotated /chatter frames when built with NROS_SAFETY_E2E=ON.
/// Consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_c_safety_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_SAFETY_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-c-talker",
                "safety",
                "linux_c_safety_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W3 — the listener half of the cross-process E2E-safety C demo (`safety`).
/// Uses `nros_cpp_subscription_register_validated`; counts CRC-valid frames.
/// Consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_c_safety_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_SAFETY_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-c-listener",
                "safety",
                "linux_c_safety_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7513 -- the C image of `placement.launch.xml`, whose one governing
/// `[host.*]` block places /talker and leaves /listener out (cached).
/// Consumed by tests/multihost_partition_bake.rs.
pub fn build_native_workspace_c_entry_placed() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_ENTRY_PLACED_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-c-native-placed", "c", "linux_placed_entry")
        })
        .map(|p| p.as_path())
}

/// phase-263 Track C — the robot1 (talker) per-host C multihost entry (cached).
pub fn build_native_workspace_c_entry_robot1() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_ENTRY_ROBOT1_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-robot1",
                "c",
                // phase-383 W10.a — GENERATED entry: the row names
                // `[image.linux_robot1]` and the name is derived
                // (`<image>_entry`), not the pre-migration ~~`native_entry_robot1`~~.
                "linux_robot1_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (services, C) — the AddTwoInts service SERVER single-node entry (cached).
/// Cross-process round-trip (issue 0096); consumed by tests/roundtrip_xprocess_e2e.rs (native_c_service cell).
pub fn build_native_workspace_c_service_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_SERVICE_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-service-server",
                "c",
                "linux_service_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (services, C) — the AddTwoInts service CLIENT single-node entry (cached). Calls
/// the server each tick + prints the server-computed sums it receives over the wire.
pub fn build_native_workspace_c_service_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_SERVICE_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-service-client",
                "c",
                "linux_service_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (actions, C) — the Fibonacci action SERVER single-node entry (cached).
/// Cross-process round-trip (issue 0096); consumed by tests/roundtrip_xprocess_e2e.rs (native_c_action cell).
pub fn build_native_workspace_c_action_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_ACTION_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-action-server",
                "c",
                "linux_action_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (actions, C) — the Fibonacci action CLIENT single-node entry (cached). Sends a
/// goal each tick + prints the server-computed result sequence's last element it receives.
pub fn build_native_workspace_c_action_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_ACTION_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-action-client",
                "c",
                "linux_action_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B6 (custom-msg, C) — the workspace-local `custom_msgs/Reading` TALKER single-node
/// entry (cached). Cross-process (issue 0096); consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_c_custom_msg_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_CUSTOM_MSG_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-c-custom-msg-talker",
                "features",
                "linux_c_custom_msg_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B6 (custom-msg, C) — the workspace-local `custom_msgs/Reading` LISTENER single-node
/// entry (cached). Subscribes + prints the decoded `sequence`/`temperature` fields it receives.
pub fn build_native_workspace_c_custom_msg_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_CUSTOM_MSG_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-c-custom-msg-listener",
                "features",
                "linux_c_custom_msg_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B4 (QoS, C) — the per-entity QoS-override TALKER single-node entry (cached).
/// Publishes `std_msgs/Int32` on /chatter with a NON-DEFAULT QoS profile (reliable +
/// transient-local + keep-last-10) set in code. Cross-process (issue 0096); consumed by
/// tests/workspace_features_e2e.rs.
pub fn build_native_workspace_c_qos_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_QOS_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-c-qos-talker",
                "features",
                "linux_c_qos_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B4 (QoS, C) — the per-entity QoS-override LISTENER single-node entry (cached).
/// Subscribes /chatter with the SAME non-default QoS profile as the talker + prints `Received: N`.
pub fn build_native_workspace_c_qos_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_QOS_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-c-qos-listener",
                "features",
                "linux_c_qos_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B4 (QoS, C++) — the per-entity QoS-override TALKER single-node entry (cached).
/// A C++ talker publishes `std_msgs/Int32` on /chatter with a NON-DEFAULT QoS profile (reliable +
/// transient-local + keep-last-10) built via the `rclcpp::QoS` builder. Cross-process (issue 0096);
/// consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_cpp_qos_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_QOS_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-cpp-qos-talker",
                "features",
                "linux_cpp_qos_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B4 (QoS, C++) — the per-entity QoS-override LISTENER single-node entry (cached).
/// Subscribes /chatter with the SAME non-default QoS profile as the talker + prints `Received: N`.
pub fn build_native_workspace_cpp_qos_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_QOS_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-cpp-qos-listener",
                "features",
                "linux_cpp_qos_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B4 (QoS, MIXED) — the QoS-override TALKER single-node entry (cached). The C
/// `qos_talker_pkg` (non-default QoS in code) reused verbatim, driven by a C++ TYPED entry carrier.
/// Cross-process (issue 0096); consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_mixed_qos_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_QOS_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-mixed-qos-talker",
                "features",
                "linux_mixed_qos_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B4 (QoS, MIXED) — the QoS-override LISTENER single-node entry (cached). The C
/// ~~`qos_listener_pkg`~~ was reused verbatim, driven by a C++ TYPED entry carrier + prints `Received: N`.
pub fn build_native_workspace_mixed_qos_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_QOS_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-mixed-qos-listener",
                "features",
                "linux_mixed_qos_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B6 (custom-msg, C++) — the workspace-local `custom_msgs/Reading` TALKER single-node
/// entry (cached). A C++ talker hand-encodes the Reading CDR (raw-CDR idiom, no generated link).
/// Cross-process (issue 0096); consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_cpp_custom_msg_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_CUSTOM_MSG_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-cpp-custom-msg-talker",
                "features",
                "linux_cpp_custom_msg_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B6 (custom-msg, C++) — the workspace-local `custom_msgs/Reading` LISTENER single-node
/// entry (cached). Subscribes + prints the decoded `sequence`/`temperature` fields it receives.
pub fn build_native_workspace_cpp_custom_msg_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_CUSTOM_MSG_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-cpp-custom-msg-listener",
                "features",
                "linux_cpp_custom_msg_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B6 (custom-msg, MIXED) — the workspace-local `custom_msgs/Reading` TALKER single-node
/// entry (cached). The C `reading_talker_pkg` reused verbatim, driven by a C++ TYPED entry carrier.
/// Cross-process (issue 0096); consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_mixed_custom_msg_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_CUSTOM_MSG_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-mixed-custom-msg-talker",
                "features",
                "linux_mixed_custom_msg_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 B6 (custom-msg, MIXED) — the workspace-local `custom_msgs/Reading` LISTENER single-node
/// entry (cached). The C ~~`reading_listener_pkg`~~ was reused verbatim, driven by a C++ TYPED entry carrier.
pub fn build_native_workspace_mixed_custom_msg_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_CUSTOM_MSG_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-mixed-custom-msg-listener",
                "features",
                "linux_mixed_custom_msg_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (services, C++) — the AddTwoInts service SERVER single-node entry (cached).
pub fn build_native_workspace_cpp_service_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_SERVICE_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-service-server",
                "cpp",
                "linux_service_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (services, C++) — the AddTwoInts service CLIENT single-node entry (cached).
pub fn build_native_workspace_cpp_service_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_SERVICE_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-service-client",
                "cpp",
                "linux_service_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (actions, C++) — the Fibonacci action SERVER single-node entry (cached).
/// Cross-process round-trip (issue 0096); consumed by tests/roundtrip_xprocess_e2e.rs (native_cpp_action cell).
pub fn build_native_workspace_cpp_action_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_ACTION_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-action-server",
                "cpp",
                "linux_action_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (actions, C++) — the Fibonacci action CLIENT single-node entry (cached). Sends a
/// goal each tick + prints the server-computed result sequence's last element it receives.
pub fn build_native_workspace_cpp_action_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_ACTION_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-action-client",
                "cpp",
                "linux_action_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (services, MIXED) — the AddTwoInts service SERVER single-node entry (cached).
/// The mixed workspace runs a C server + a C client (the cross-language cpp-client variant is
/// blocked on the action_msgs cpp-codegen gap — see the phase doc).
pub fn build_native_workspace_mixed_service_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_SERVICE_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-mixed-native-service-server",
                "mixed",
                "linux_service_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A1 (services, MIXED) — the AddTwoInts service CLIENT single-node entry (cached).
pub fn build_native_workspace_mixed_service_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_SERVICE_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-mixed-native-service-client",
                "mixed",
                "linux_service_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (actions, MIXED) — the Fibonacci action SERVER single-node entry (cached).
/// The mixed workspace runs a C server + a C client (the cross-language cpp variant is blocked
/// on the action_msgs cpp-codegen gap — see the phase doc).
pub fn build_native_workspace_mixed_action_server_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_ACTION_SERVER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-mixed-native-action-server",
                "mixed",
                "linux_action_server_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 A4 (actions, MIXED) — the Fibonacci action CLIENT single-node entry (cached).
pub fn build_native_workspace_mixed_action_client_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_ACTION_CLIENT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-mixed-native-action-client",
                "mixed",
                "linux_action_client_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 Track C — the robot2 (listener) per-host C multihost entry (cached).
pub fn build_native_workspace_c_entry_robot2() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_ENTRY_ROBOT2_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-native-robot2",
                "c",
                // phase-383 W10.a — see robot1 above.
                "linux_robot2_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 C2a — the threadx-linux C workspace EMBEDDED entry (cached). Built
/// into its own `build-workspace-fixtures-threadx` dir (one board per configure)
/// with a compile-time-baked `tcp/127.0.0.1:<port>` locator so the host-sim
/// connects over the nsos POSIX-`connect()` shim with NO veth bridge / root.
pub fn build_threadx_linux_workspace_c_entry() -> TestResult<&'static Path> {
    THREADX_LINUX_WORKSPACE_C_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-threadx-linux",
                "c",
                // `threadx_entry`, not the `native_`-prefixed one — the manifest row
                // and the workspace agree on the former (issue 0411). phase-331
                // W2b unified entry names to the platform vocabulary and this
                // resolver kept the old spelling, so the cell reported
                // "[SKIPPED] not built" for a fixture that had been built all
                // along: a missing binary and an absent toolchain look identical
                // from here.
                "threadx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// issue 1286 follow-up — the rv-virt (riscv64 QEMU virt) C workspace EMBEDDED
/// entry (cached). A migrated row: `nros build` generates the root, so the
/// entry lands at the top of the row's `build_subdir`, with a compile-time-baked
/// `tcp/10.0.2.2:<port>` locator the slirp guest dials.
pub fn build_threadx_riscv64_workspace_c_entry() -> TestResult<&'static Path> {
    THREADX_RISCV64_WORKSPACE_C_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-c-threadx-riscv64", "c", "riscv_threadx_entry")
        })
        .map(|p| p.as_path())
}

/// phase-370 W3 — the FreeRTOS POSIX simulator C workspace embedded entry (cached).
///
/// Both languages share one `build-workspace-fixtures-freertos-posix` dir per
/// workspace, matching the manifest rows. No baked locator and no slirp net:
/// the RMW is host CycloneDDS over the host's own stack, so the entry needs
/// nothing the `linux` rows do not.
pub fn build_freertos_posix_workspace_c_entry() -> TestResult<&'static Path> {
    FREERTOS_POSIX_WORKSPACE_C_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-c-freertos-posix", "c", "freertos_posix_entry")
        })
        .map(|p| p.as_path())
}

/// GitHub #7064 — levels-cpp's three preemption levels on FreeRTOS mps3-an536
/// under QEMU (`mps3_an536` image). It is a row of the (FreertosMps2, Cpp,
/// RealtimeSchedTasks) cell, since the board has no matrix axis (GitHub #6439),
/// so it bakes that cell's router port behind the slirp gateway.
pub fn build_freertos_an536_workspace_cpp_levels_entry() -> TestResult<&'static Path> {
    FREERTOS_AN536_WORKSPACE_CPP_LEVELS_ENTRY_BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "workspace-cpp-mps3-an536-freertos-levels",
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosMps2,
                    crate::matrix::Lang::Cpp,
                    crate::matrix::Workload::RealtimeSchedTasks,
                ),
            );
            build_workspace_cmake_entry(
                "workspace-cpp-mps3-an536-freertos-levels",
                "cpp",
                "mps3_an536_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7064 — levels-cpp's three preemption levels on the FreeRTOS POSIX
/// simulator (`freertos_posix` image). Its locator is baked
/// (`tcp/127.0.0.1:<port_of>`), so the cell starts a router there.
pub fn build_freertos_posix_workspace_cpp_levels_entry() -> TestResult<&'static Path> {
    FREERTOS_POSIX_WORKSPACE_CPP_LEVELS_ENTRY_BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "workspace-cpp-freertos-posix-levels",
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosPosix,
                    crate::matrix::Lang::Cpp,
                    crate::matrix::Workload::RealtimeSchedTasks,
                ),
            );
            build_workspace_cmake_entry(
                "workspace-cpp-freertos-posix-levels",
                "cpp",
                "freertos_posix_entry",
            )
        })
        .map(|p| p.as_path())
}

/// issue 2342 (phase-546) — the same board's zenoh C entry, over zenoh-pico's
/// FreeRTOS host-socket arm. Its locator is baked by the image
/// (`tcp/127.0.0.1:<port_of>`), so the cell starts a router there.
pub fn build_freertos_posix_workspace_c_zenoh_entry() -> TestResult<&'static Path> {
    FREERTOS_POSIX_WORKSPACE_C_ZENOH_ENTRY_BINARY
        .get_or_try_init(|| {
            // issue 1581 — the image must dial the router this cell's test
            // starts on `port_of`; a drift names both instead of reading as
            // "no delivery".
            crate::fixtures::baked_locator::assert_row_dials_port(
                "workspace-c-freertos-posix-zenoh",
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosPosix,
                    crate::matrix::Lang::C,
                    crate::matrix::Workload::EntryPubsub,
                ),
            );
            build_workspace_cmake_entry(
                "workspace-c-freertos-posix-zenoh",
                "c",
                "freertos_posix_zenoh_entry",
            )
        })
        .map(|p| p.as_path())
}

/// The board's Rust road: the rust workspace's default talker/listener pair as
/// `[image.freertos_posix]`, over zenoh-pico's FreeRTOS host-socket arm. A host
/// build, so the binary sits at the row's target dir with no triple. Its
/// locator is baked (`tcp/127.0.0.1:<port_of>`), so the cell starts a router
/// there.
pub fn build_freertos_posix_workspace_rust_entry() -> TestResult<&'static Path> {
    static FREERTOS_POSIX_WORKSPACE_RUST_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    FREERTOS_POSIX_WORKSPACE_RUST_ENTRY_BINARY
        .get_or_try_init(|| {
            // issue 1581 — the image must dial the router this cell starts.
            crate::fixtures::baked_locator::assert_row_dials_port(
                "workspace-rust-freertos-posix",
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosPosix,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::EntryPubsub,
                ),
            );
            build_workspace_rust_generated_entry(
                "workspace-rust-freertos-posix",
                "freertos_posix_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-370 W3 — the C++ projection of the cyclone entry above.
pub fn build_freertos_posix_workspace_cpp_entry() -> TestResult<&'static Path> {
    FREERTOS_POSIX_WORKSPACE_CPP_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-freertos-posix",
                "cpp",
                "freertos_posix_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 C2b — the FreeRTOS (QEMU MPS2-AN385) C workspace embedded entry (cached).
/// Built into its own `build-workspace-fixtures-freertos` dir (one board per configure,
/// cross-compiled thumbv7m via the workspace-root toolchain map) with a baked
/// `tcp/10.0.2.2:<port>` locator the QEMU slirp guest dials (RFC-0103 D10).
pub fn build_freertos_workspace_c_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_C_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-c-freertos", "c", "freertos_entry")
        })
        .map(|p| p.as_path())
}

/// phase-263 C2b — the NuttX (QEMU arm-virt) C workspace embedded entry (cached). The
/// multi-node talker + listener are linked INTO the NuttX kernel by the cargo `nros-nuttx-ffi`
/// build (the bootable `armv7a-nuttx-eabihf` ELF); the connect locator (`tcp/10.0.2.2:<port>`,
/// dialed through the QEMU slirp gateway) is baked via the NanoRosEntry COMPILE_DEFINITIONS
/// ferried into the cc-rs entry-TU compile. Built into its own `build-workspace-fixtures-nuttx`
/// dir via the `<entry>_build` cargo target (the host `add_executable` is EXCLUDE_FROM_ALL).
pub fn build_nuttx_workspace_c_entry() -> TestResult<&'static Path> {
    NUTTX_WORKSPACE_C_ENTRY_BINARY
        .get_or_try_init(|| build_workspace_cmake_entry("workspace-c-nuttx", "c", "nuttx_entry"))
        .map(|p| p.as_path())
}

/// phase-281 W3-nuttx — the 2-sched-task **C++** realtime NuttX (QEMU arm-virt) entry
/// (`realtime-cpp`): ctrl (high sched task, 10 ms) + telem (low sched task, 100 ms) C++
/// nodes over ONE shared session via `NuttxBoard::run_sched_tasks` (RFC-0015 Model 1,
/// one pthread per sched task). The FIRST full nuttx link + runtime proof of the
/// W3(nuttx) `nros_board_nuttx_run_sched_tasks` seam. Kernel-linked via cargo
/// `nros-nuttx-ffi` into the bootable `armv7a-nuttx-eabihf` ELF; the connect
/// locator (`tcp/10.0.2.2:<port>`, dialed through the QEMU slirp gateway) is baked
/// via the NanoRosEntry COMPILE_DEFINITIONS ferried into the cc-rs entry-TU
/// compile. Built into its own `build-workspace-fixtures-nuttx` dir.
pub fn build_nuttx_workspace_cpp_realtime_entry() -> TestResult<&'static Path> {
    NUTTX_WORKSPACE_CPP_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-nuttx-realtime",
                "realtime-cpp",
                "nuttx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-281 W3-nuttx — the 2-sched-task **C** realtime NuttX (QEMU arm-virt) entry
/// (`realtime-c`): ctrl (high sched task, 10 ms) + telem (low sched task, 100 ms) C nodes
/// over ONE shared session via `NuttxBoard::run_sched_tasks` (RFC-0015 Model 1, one
/// pthread per sched task). The C sibling of the C++ `build_nuttx_workspace_cpp_realtime_entry`
/// and of the pure-C `build_nuttx_workspace_c_entry`. Kernel-linked via cargo
/// `nros-nuttx-ffi` into the bootable `armv7a-nuttx-eabihf` ELF; the connect
/// locator (`tcp/10.0.2.2:<port>`, dialed through the QEMU slirp gateway) is baked
/// via the NanoRosEntry COMPILE_DEFINITIONS ferried into the cc-rs entry-TU
/// compile. Built into its own `build-workspace-fixtures-nuttx` dir.
pub fn build_nuttx_workspace_c_realtime_entry() -> TestResult<&'static Path> {
    NUTTX_WORKSPACE_C_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-c-nuttx-realtime", "realtime-c", "nuttx_entry")
        })
        .map(|p| p.as_path())
}

/// #199 follow-up — the 2-sched-task **C++** realtime NuttX rv-virt (riscv32) entry
/// (`realtime-cpp/src/riscv_nuttx_entry`), the riscv sibling of the arm
/// `workspace-cpp-nuttx-realtime` entry. Built by `just nuttx
/// build-riscv-c-workspaces`; consumed by `realtime_sched_tasks_e2e` (once
/// ~~`realtime_sched_tasks_cpp_riscv_nuttx_e2e`~~).
pub fn build_nuttx_riscv_workspace_cpp_realtime_entry() -> TestResult<&'static Path> {
    static NUTTX_RISCV_WORKSPACE_CPP_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NUTTX_RISCV_WORKSPACE_CPP_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-nuttx-riscv-realtime",
                "realtime-cpp",
                "riscv_nuttx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// #199 follow-up — the 2-sched-task **C** realtime NuttX rv-virt (riscv32) entry
/// (`realtime-c/src/riscv_nuttx_entry`), the riscv sibling of
/// [`build_nuttx_workspace_c_realtime_entry`]. Built by `just nuttx
/// build-riscv-c-workspaces`; consumed by `realtime_sched_tasks_e2e` (once
/// ~~`realtime_sched_tasks_c_riscv_nuttx_e2e`~~).
pub fn build_nuttx_riscv_workspace_c_realtime_entry() -> TestResult<&'static Path> {
    static NUTTX_RISCV_WORKSPACE_C_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NUTTX_RISCV_WORKSPACE_C_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-nuttx-riscv-realtime",
                "realtime-c",
                "riscv_nuttx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-281 W3-nuttx — the 2-sched-task **Rust** realtime NuttX (QEMU arm-virt) entry
/// (`realtime-rust/src/nuttx_entry`): ctrl (high sched task, 10 ms) + telem (low
/// sched task, 100 ms) Rust nodes over ONE shared session via `<QemuArmVirt>::run_sched_tasks`
/// (RFC-0015 Model 1, one `std::thread` per sched task — NuttX is `std` + zenoh-pico
/// `Z_FEATURE_MULTI_THREAD = 1`). Closes the LAST cell (rust×nuttx) of the
/// convergence matrix. Unlike the C/C++ nuttx entries (kernel-linked via CMake),
/// this is a pure-cargo cross build (`--target armv7a-nuttx-eabihf`, build-std),
/// so it resolves the prebuilt binary directly from the row's `target_dir`
/// (`target-fixtures/nuttx/armv7a-nuttx-eabihf/<carve-out profile>/nuttx_entry`) at the
/// `release` profile — the 177.8.c CGU-miscompile dodge the NuttX cargo lane forces.
/// Built by `just nuttx build-examples` (→ `workspace-fixtures-build.sh nuttx rust`).
/// phase-285 W6 (issue 0165) — the rv-virt (riscv32) sibling of the arm entry
/// above: `realtime-rust/src/riscv_nuttx_entry`, built by the
/// `workspace-rust-nuttx-riscv-realtime` fixture row (`just nuttx
/// build-riscv-rust`).
pub fn build_nuttx_riscv_workspace_rust_realtime_entry() -> TestResult<&'static Path> {
    NUTTX_RISCV_WORKSPACE_RUST_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            let fixture_id = "workspace-rust-nuttx-riscv-realtime";
            workspace_example_dir("realtime-rust")?;
            let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
            // phase-336 — the NuttX carve-out profile (see NUTTX_RUST_PROFILE);
            // `workspace-fixtures-build.sh` builds these rows at it.
            let binary_path = target_dir.join(format!(
                "riscv32imac-unknown-nuttx-elf/{}/riscv_nuttx_entry",
                nros_cargo_profile::target_dir(nros_cargo_profile::NUTTX_RUST_PROFILE)
            ));
            let binary = require_prebuilt_workspace_binary(
                fixture_id,
                &binary_path,
                &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
            )?;
            // issue 1581 — the image must dial the router this cell's test starts.
            crate::fixtures::baked_locator::assert_row_dials_port(
                fixture_id,
                crate::alloc::port_of(
                    crate::matrix::PlatformId::NuttxRiscv,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::RealtimeSchedTasks,
                ),
            );
            Ok(binary)
        })
        .map(|p| p.as_path())
}

/// Resolve the prebuilt riscv-nuttx (rv-virt) C talker kernel ELF (cached).
///
/// #199 follow-up — the first riscv-nuttx C-lane RUNTIME fixture:
/// `examples/rv-virt-nuttx/c/talker`, a one-package workspace since phase-531
/// W6 (its `[[workspace_fixture]]` row, built by `just nuttx
/// build-riscv-c-workspaces`), whose image states the `tcp/10.0.2.2:8700`
/// locator. `build_example_cmake_rmw` resolves it through that row (its
/// generated entry; the program name is not consulted). Consumed by
/// `c_riscv_nuttx_e2e`.
pub fn build_nuttx_riscv_c_talker() -> TestResult<&'static Path> {
    static NUTTX_RISCV_C_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NUTTX_RISCV_C_TALKER_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("rv-virt-nuttx/c/talker", "nuttx_riscv_c_talker", Rmw::Zenoh)
        })
        .map(|p| p.as_path())
}

pub fn build_nuttx_workspace_rust_realtime_entry() -> TestResult<&'static Path> {
    NUTTX_WORKSPACE_RUST_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            let fixture_id = "workspace-rust-nuttx-realtime";
            workspace_example_dir("realtime-rust")?;
            let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
            let binary_path = target_dir.join(format!(
                "armv7a-nuttx-eabihf/{}/nuttx_entry",
                nros_cargo_profile::target_dir(nros_cargo_profile::NUTTX_RUST_PROFILE)
            ));
            let binary = require_prebuilt_workspace_binary(
                fixture_id,
                &binary_path,
                &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
            )?;
            // issue 1581 — the image must dial the router this cell's test starts.
            crate::fixtures::baked_locator::assert_row_dials_port(
                fixture_id,
                crate::alloc::port_of(
                    crate::matrix::PlatformId::NuttxArm,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::RealtimeSchedTasks,
                ),
            );
            Ok(binary)
        })
        .map(|p| p.as_path())
}

/// phase-297 W5 (RFC-0053) — the 2-sched-task **Rust** realtime ThreadX-Linux entry
/// (`realtime-rust/src/threadx_entry`): ctrl (high sched task, 10 ms) + telem
/// (low sched task, 100 ms) Rust nodes over ONE shared session via
/// `<ThreadxLinux>::run_sched_tasks` (one ThreadX thread per sched task, stacks from the
/// shared byte pool — `nros_threadx_create_task`). Hosted simulation: a plain
/// host cargo cross-dir build (ThreadX threads are
/// pthreads, NSOS host sockets — no QEMU), so it resolves the prebuilt binary
/// from the row's `target_dir` at the default fixture profile — FLAT, with no
/// triple segment: the row used to carry `target = "x86_64-unknown-linux-gnu"`,
/// which both spliced a triple in here and made the build fail on every non-x86
/// host. Omitting the row's `target` is what "host build" actually means. Built by
/// `workspace-fixtures-build.sh threadx-linux rust`
/// (`just threadx_linux build-fixtures`).
pub fn build_threadx_workspace_rust_realtime_entry() -> TestResult<&'static Path> {
    static THREADX_WORKSPACE_RUST_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    THREADX_WORKSPACE_RUST_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            let fixture_id = "workspace-rust-threadx-linux-realtime";
            workspace_example_dir("realtime-rust")?;
            let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
            let binary_path =
                target_dir.join(format!("{}/threadx_entry", cargo_target_profile_dir()));
            let binary = require_prebuilt_workspace_binary(
                fixture_id,
                &binary_path,
                &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
            )?;
            // issue 1581 — the image must dial the router this cell's test starts.
            crate::fixtures::baked_locator::assert_row_dials_port(
                fixture_id,
                crate::alloc::port_of(
                    crate::matrix::PlatformId::ThreadxLinux,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::RealtimeSchedTasks,
                ),
            );
            Ok(binary)
        })
        .map(|p| p.as_path())
}

/// phase-263 C2c — the threadx-linux C++ workspace embedded entry (cached).
pub fn build_threadx_linux_workspace_cpp_entry() -> TestResult<&'static Path> {
    THREADX_LINUX_WORKSPACE_CPP_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-cpp-threadx-linux", "cpp", "threadx_entry")
        })
        .map(|p| p.as_path())
}

/// Issue 1624 — the FreeRTOS QEMU MPS3-AN536 (Cortex-R52) C++ CycloneDDS
/// workspace entry, `[image.mps3_an536]`. The emulated twin of the link-only
/// S32Z270 row: the one non-zenoh FreeRTOS image this tree can BOOT, so the
/// one whose `nros: heap peak` line the non-zenoh heap default is derived from.
pub fn build_freertos_workspace_cpp_an536_entry() -> TestResult<&'static Path> {
    static FREERTOS_WORKSPACE_CPP_AN536_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    FREERTOS_WORKSPACE_CPP_AN536_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-mps3-an536-freertos",
                "cpp",
                "mps3_an536_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-441 W6 — the same board's C++ talker as a CycloneDDS guest behind
/// QEMU user-mode networking, `slirp_bringup:mps3_an536_slirp`. Its own
/// configure (`-cfg<hash>`) because its bringup bakes a different
/// `rmw/cyclonedds.xml` than `demo_bringup`'s, and that file compiles into the
/// shared Cyclone backend build.
pub fn build_freertos_workspace_cpp_an536_slirp_entry() -> TestResult<&'static Path> {
    static FREERTOS_WORKSPACE_CPP_AN536_SLIRP_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    FREERTOS_WORKSPACE_CPP_AN536_SLIRP_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-mps3-an536-freertos-slirp",
                "cpp",
                "mps3_an536_slirp_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7096 — the demo bringup's `an536_talker_board_clock`: the
/// mps3-an536 C++ talker beside `clock_report`, its wall clock the board's
/// PL031 RTC. Row `workspace-cpp-mps3-an536-freertos-clock-board`.
pub fn build_freertos_workspace_cpp_an536_clock_board_entry() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-mps3-an536-freertos-clock-board",
                "cpp",
                "an536_talker_board_clock_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Issue #6315 — the same board's Rust talker: the board's `nros new` talker
/// node in `an536_talker_bringup`, row `freertos-rust-zenoh-an536-talker`.
pub fn build_freertos_rust_an536_talker() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "freertos-rust-zenoh-an536-talker",
                "armv8r-none-eabihf",
                "an536_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7437 -- the async service client image on FreeRTOS on MPS2-AN385,
/// row `async-service-client-freertos`: replies and contract timeouts for
/// requests sent from `tick` and from a timer callback.
pub fn build_async_service_client_freertos() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "async-service-client-freertos",
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosMps2,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::AsyncServiceClient,
                ),
            );
            build_workspace_rust_cross_entry(
                "async-service-client-freertos",
                "thumbv7m-none-eabi",
                "freertos_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #6820 — the pass-tail handoff image on FreeRTOS on MPS2-AN385, row
/// `pass-tail-handoff-freertos`: the executor's lock released between two
/// pieces of a pass tail.
pub fn build_pass_tail_handoff_freertos() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "pass-tail-handoff-freertos",
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosMps2,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::PassTailHandoff,
                ),
            );
            build_workspace_rust_cross_entry(
                "pass-tail-handoff-freertos",
                "thumbv7m-none-eabi",
                "handoff_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #6820 — its negative control, row
/// `pass-tail-handoff-freertos-whole`: the same image built with
/// `executor.measure_whole_tail`, holding the lock across the whole tail.
pub fn build_pass_tail_handoff_freertos_whole() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "pass-tail-handoff-freertos-whole",
                crate::alloc::PASS_TAIL_HANDOFF_WHOLE_PORT,
            );
            build_workspace_rust_cross_entry(
                "pass-tail-handoff-freertos-whole",
                "thumbv7m-none-eabi",
                "handoff_whole_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7073 — the trace-capture acceptance image on FreeRTOS on POSIX,
/// row `trace-capture-freertos-posix`: one timer, one application marker,
/// the callback trace and its ring on.
pub fn build_trace_capture_freertos_posix() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "trace-capture-freertos-posix",
                crate::alloc::TRACE_CAPTURE_FREERTOS_POSIX_PORT,
            );
            build_workspace_rust_generated_entry(
                "trace-capture-freertos-posix",
                "freertos_posix_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7073 — the same image on MPS3-AN536 under QEMU, row
/// `trace-capture-an536`.
pub fn build_trace_capture_an536() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "trace-capture-an536",
                crate::alloc::TRACE_CAPTURE_AN536_PORT,
            );
            build_workspace_rust_cross_entry(
                "trace-capture-an536",
                "armv8r-none-eabihf",
                "an536_entry",
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7073 -- the same image with an 8-record ring, row
/// `trace-capture-an536-small-ring`, for the capture read from guest memory.
pub fn build_trace_capture_an536_small_ring() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            crate::fixtures::baked_locator::assert_row_dials_port(
                "trace-capture-an536-small-ring",
                crate::alloc::TRACE_CAPTURE_AN536_SMALL_RING_PORT,
            );
            build_workspace_rust_cross_entry(
                "trace-capture-an536-small-ring",
                "armv8r-none-eabihf",
                "an536_small_ring_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Issue #6315 — the Rust listener twin of
/// [`build_freertos_rust_an536_talker`], row
/// `freertos-rust-zenoh-an536-listener`.
pub fn build_freertos_rust_an536_listener() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "freertos-rust-zenoh-an536-listener",
                "armv8r-none-eabihf",
                "an536_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-441 W6, fragmented leg (issue 0917) — `slirp_bringup`'s second image,
/// `mps3_an536_slirp_bulk`: a LISTENER for an 8-fragment `std_msgs/String`.
/// The same bringup, so the same configure as
/// [`build_freertos_workspace_cpp_an536_slirp_entry`].
pub fn build_freertos_workspace_cpp_an536_slirp_bulk_entry() -> TestResult<&'static Path> {
    static FREERTOS_WORKSPACE_CPP_AN536_SLIRP_BULK_ENTRY_BINARY: OnceCell<PathBuf> =
        OnceCell::new();
    FREERTOS_WORKSPACE_CPP_AN536_SLIRP_BULK_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-mps3-an536-freertos-slirp-bulk",
                "cpp",
                "mps3_an536_slirp_bulk_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 C2c — the FreeRTOS (QEMU MPS2-AN385) C++ workspace embedded entry (cached).
pub fn build_freertos_workspace_cpp_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_CPP_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-cpp-freertos", "cpp", "freertos_entry")
        })
        .map(|p| p.as_path())
}

/// phase-274 W3 (#126) — the 2-sched-task C++ realtime FreeRTOS/mps2 entry
/// (`realtime-cpp`): ctrl (high sched task, 10 ms) + telem (low sched task, 100 ms)
/// over one shared session via `FreertosBoard::run_sched_tasks` (RFC-0015 Model 1).
/// issue 0636 gap 2 — the 2-sched-task **Rust** realtime FreeRTOS/mps2 entry
/// (`realtime-rust`): ctrl (high, 10 ms) + telem (low, 100 ms) over one shared
/// session via `Mps2An385Freertos::run_sched_tasks` → `run_sched_tasks_entry`.
///
/// That Rust path was exported from `nros-board-freertos` and reachable from
/// the `nros::main!` macro with NO consumer anywhere: every FreeRTOS realtime
/// fixture was C or C++, and the one Rust FreeRTOS entry (`workspaces/rust`) is
/// single-sched-task `run_entry`. So it is the arm #0636's boot-sched-task fix had to be
/// reasoned onto rather than measured — which is the gap this closes.
///
/// A CARGO row, unlike its C/C++ siblings' cmake ones: the entry is a
/// `#![no_std] #![no_main]` bin cross-built for `thumbv7m-none-eabi`.
pub fn build_freertos_workspace_rust_realtime_entry() -> TestResult<&'static Path> {
    static FREERTOS_WORKSPACE_RUST_REALTIME_ENTRY_BINARY: OnceCell<PathBuf> = OnceCell::new();
    FREERTOS_WORKSPACE_RUST_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            let fixture_id = "workspace-rust-freertos-realtime";
            workspace_example_dir("realtime-rust")?;
            let target_dir = crate::fixtures::groups::workspace_artifact_dir(fixture_id)?;
            let binary_path = target_dir.join(format!(
                "thumbv7m-none-eabi/{}/freertos_realtime_entry",
                cargo_target_profile_dir()
            ));
            let binary = require_prebuilt_workspace_binary(
                fixture_id,
                &binary_path,
                &target_dir.join(workspace_fixture_stamp_name(fixture_id)),
            )?;
            // issue 1581 — the image must dial the router this cell's test starts.
            crate::fixtures::baked_locator::assert_row_dials_port(
                fixture_id,
                crate::alloc::port_of(
                    crate::matrix::PlatformId::FreertosMps2,
                    crate::matrix::Lang::Rust,
                    crate::matrix::Workload::RealtimeSchedTasks,
                ),
            );
            Ok(binary)
        })
        .map(|p| p.as_path())
}

/// phase-497 W3 (RFC-0103 D10a) — one image of the FreeRTOS multihost pair on
/// the host bridge (`workspaces/rust`'s `[network.br]`): its binary, and the
/// network file `nros build` wrote for it (`build/nros/net/<image>.toml`),
/// which the launcher renders into `-nic`. `which` is `robot1` (talker) or
/// `robot2` (listener).
pub fn freertos_bridge_pair_image(which: &str) -> TestResult<(PathBuf, PathBuf)> {
    let image = format!("freertos_br_{which}");
    let fixture_id = format!("workspace-rust-freertos-br-{which}");
    let ws = workspace_example_dir("rust")?;
    let target_dir = crate::fixtures::groups::workspace_artifact_dir(&fixture_id)?;
    let binary_path = target_dir.join(format!(
        "thumbv7m-none-eabi/{}/{image}_entry",
        cargo_target_profile_dir()
    ));
    let binary = require_prebuilt_workspace_binary(
        &fixture_id,
        &binary_path,
        &target_dir.join(workspace_fixture_stamp_name(&fixture_id)),
    )?;
    Ok((
        binary,
        ws.join("build/nros/net").join(format!("{image}.toml")),
    ))
}

pub fn build_freertos_workspace_cpp_realtime_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_CPP_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-freertos-realtime",
                "realtime-cpp",
                "freertos_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-427 W12 (issue 1247) — the FREESTANDING `SHAPE rclcpp` entry
/// (`realtime-cpp-subnode-portable`): ONE `subnode_pkg::SubNode`, which IS-A
/// `rclcpp::NodeWithTimers<2>` IS-A `rclcpp::Node`, with two callback groups on
/// two sched tasks, cross-linked for `thumbv7m-none-eabi`.
///
/// Its groups span sched tasks, so the plan's `ExecutorShape` is `SchedContexts` and
/// not `SchedTasks` — the generated entry is `FreertosBoard::run_components` plus
/// the sched-context ABI, unlike the `run_sched_tasks` siblings above.
///
/// Resolving it here rather than only building it is what makes the freshness
/// of the image a CHECKED property: this goes through the same staleness probe
/// as every other fixture, so a museum binary is a STALE verdict with its
/// `probe:` accounting rather than a quietly passing assertion.
pub fn build_freertos_workspace_cpp_subnode_portable_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_CPP_SUBNODE_PORTABLE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-freertos-realtime-subnode-portable",
                "realtime-cpp-subnode-portable",
                "freertos_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-281 W2 — the 2-sched-task **C** realtime FreeRTOS/mps2 entry
/// (`realtime-c`): ctrl (high sched task, 10 ms) + telem (low sched task, 100 ms)
/// over one shared session via `FreertosBoard::run_sched_tasks` → the shared C
/// `nros_board_freertos_run_sched_tasks` glue (RFC-0015 Model 1). Proves that shared
/// C run_sched_tasks impl drives a C *node*, not only a C++ one.
pub fn build_freertos_workspace_c_realtime_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_C_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-c-freertos-realtime",
                "realtime-c",
                "freertos_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 C2c — the MIXED (C + C++ + Rust) threadx-linux embedded entry (cached). The
/// Rust heartbeat node links via the `nros_ws_runtime` umbrella (host x86_64 triple).
pub fn build_threadx_linux_workspace_mixed_entry() -> TestResult<&'static Path> {
    THREADX_LINUX_WORKSPACE_MIXED_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-mixed-threadx-linux", "mixed", "threadx_entry")
        })
        .map(|p| p.as_path())
}

/// phase-263 C2c — the MIXED (C + C++ + no_std Rust) FreeRTOS QEMU embedded entry (cached).
/// The Rust heartbeat node compiles no_std (thumbv7m); the nros_ws_runtime umbrella
/// cross-compiles + re-points NanoRosCpp for the board.
pub fn build_freertos_workspace_mixed_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_MIXED_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-mixed-freertos", "mixed", "freertos_entry")
        })
        .map(|p| p.as_path())
}

/// Native C++ workspace Entry pkg fixture.
pub fn build_native_workspace_cpp_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-cpp-native", "cpp", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// Phase 269 W1 — the parameterised C++ workspace Entry pkg fixture (`features`).
/// Reads live `publish_period_ms` via `nros_cpp_get_param_integer` (executor handle
/// saved from `node.executor_handle()` at configure time); consumed by
/// tests/cpp_c_param_live_read_e2e.rs.
pub fn build_native_workspace_cpp_params_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_PARAMS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-cpp-params",
                "features",
                "linux_cpp_params_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-426 W5 — the CROSS-LANGUAGE parameter entry (`features`,
/// `linux_mixed_params`). One node whose C++ half declares `publish_period_ms`
/// and reads `scale`, and whose C half declares `scale` and reads
/// `publish_period_ms` — the acceptance W5 stated and did not build, because
/// `c_params` / `cpp_params` are single-language images that never cross.
/// Consumed by tests/cpp_c_param_live_read_e2e.rs.
pub fn build_native_workspace_mixed_params_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_PARAMS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-mixed-params",
                "features",
                "linux_mixed_params_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W2 — the managed-node (lifecycle) C++ workspace Entry pkg fixture (`managed`).
/// Boots the talker node to `active` via `nros_cpp_lifecycle_register_node`; consumed by
/// tests/workspace_features_e2e.rs.
pub fn build_native_workspace_cpp_lifecycle_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_LIFECYCLE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-features-cpp-lifecycle",
                "features",
                "linux_cpp_lifecycle_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 270 (#103) — the wrapper-managed C++ lifecycle entry (`managed`,
/// `linux_managed_entry`). Boots `ManagedTalker`, which drives REP-2002 itself via
/// `nros::LifecycleNode` (register_services + autostart(Active)); consumed by
/// tests/cpp_lifecycle_node_wrapper_e2e.rs.
pub fn build_native_workspace_cpp_lifecycle_managed_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_LIFECYCLE_MANAGED_ENTRY_BINARY
        .get_or_try_init(|| {
            // Issue 0257 — the managed bringup bakes a larger executor callback
            // arena (NROS_EXECUTOR_MAX_CBS=8), which probes a DIFFERENT executor
            // size than the sibling `workspace-cpp-native-lifecycle` row. They
            // must NOT share `build-workspace-fixtures` (the per-build-tree
            // `nros_config_generated.h` would disagree and trip the sizes-mirror
            // guard), so `fixtures.toml` gives this row its own
            // `build-workspace-fixtures-managed` — resolve the entry from there.
            build_workspace_cmake_entry(
                "workspace-managed-cpp-native",
                "managed",
                "linux_managed_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W3 — the talker half of the cross-process E2E-safety C++ demo (`safety`).
/// Publishes CRC-annotated /chatter frames when built with NROS_SAFETY_E2E=ON.
/// Consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_cpp_safety_talker_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_SAFETY_TALKER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-cpp-talker",
                "safety",
                "linux_cpp_safety_talker_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W3 — the listener half of the cross-process E2E-safety C++ demo (`safety`).
/// Uses `node.create_subscription_with_safety<M>()` typed API + IntegrityStatus callback.
/// Consumed by tests/workspace_features_e2e.rs.
pub fn build_native_workspace_cpp_safety_listener_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_SAFETY_LISTENER_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-cpp-listener",
                "safety",
                "linux_cpp_safety_listener_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7556.
/// The mixed C++/Rust `linux_companion` image of the `safety` workspace, whose contract
/// carries /chatter as E2E companion frames: its generated C++ entry installs
/// the companion table before any node exists (cached). Consumed by
/// tests/safety_e2e.rs.
pub fn build_native_workspace_cpp_companion_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_COMPANION_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-cpp-companion",
                "safety",
                "linux_companion_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7719.
/// The `freertos_companion` image of the `safety` workspace: the
/// `linux_companion` launch built for QEMU MPS2-AN385, its companion table from
/// the contract and its freertos realization (cached). Consumed by
/// tests/freertos_companion_e2e.rs.
pub fn build_freertos_workspace_companion_entry() -> TestResult<&'static Path> {
    FREERTOS_WORKSPACE_COMPANION_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-companion-freertos",
                "safety",
                "freertos_companion_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7582.
/// The `linux_c_deadline` image of the `safety` workspace: its generated C
/// entry installs the contract's requested-deadline table, and the listener's
/// own handler runs when /chatter stays silent (cached). Consumed by
/// tests/safety_e2e.rs.
pub fn build_native_workspace_c_deadline_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_DEADLINE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-c-deadline",
                "safety",
                "linux_c_deadline_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7582.
/// The `linux_cpp_deadline` image of the `safety` workspace: its generated C++
/// entry installs the contract's requested-deadline table, and the listener's
/// rclcpp `deadline_callback` runs when /chatter stays silent (cached).
/// Consumed by tests/safety_e2e.rs.
pub fn build_native_workspace_cpp_deadline_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_DEADLINE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-cpp-deadline",
                "safety",
                "linux_cpp_deadline_entry",
            )
        })
        .map(|p| p.as_path())
}

// GitHub #7789.
/// The `linux_cpp_entry_param_deadline` image of the `safety` workspace: a
/// generated C++ entry installs a Rust listener whose requested deadline on
/// /chatter comes from a launch parameter, handing it the node's
/// `qos_overrides.*` table across the install seam (cached). Consumed by
/// tests/safety_e2e.rs.
pub fn build_native_workspace_cpp_entry_param_deadline() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_ENTRY_PARAM_DEADLINE_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-safety-cpp-entry-param-deadline",
                "safety",
                "linux_cpp_entry_param_deadline_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 269 W4 — the 2-sched-task sched-context C realtime workspace entry (cached).
/// Schedules ctrl_node (10 ms, high-priority sched context) and telem_node
/// (100 ms, low-priority sched context) via nros_cpp_create_sched_context +
/// nros_cpp_node_create_ex. Consumed by tests/realtime_sched_tasks_c_e2e.rs.
pub fn build_native_workspace_c_realtime_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_C_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-c-native-realtime", "realtime-c", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// Phase 269 W4 — the 2-sched-task sched-context C++ realtime workspace entry (cached).
/// Schedules ctrl_node (10 ms, high-priority sched context) and telem_node
/// (100 ms, low-priority sched context) via nros_cpp_create_sched_context +
/// NodeBuilder::sched(). Consumed by tests/realtime_sched_tasks_cpp_e2e.rs.
pub fn build_native_workspace_cpp_realtime_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-realtime",
                "realtime-cpp",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Issue 1733 — the native DERIVED-sched-task C++ entry (cached): `derived-sched-tasks-cpp`'s
/// four components, one derived sched task each, three of them spawned over the boot
/// executor's session by `nros_board_native_run_sched_tasks_in`.
pub fn build_native_workspace_cpp_derived_sched_tasks_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_DERIVED_SCHED_TASKS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-derived-sched-tasks",
                "derived-sched-tasks-cpp",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-509 P10 -- the native LEVELS C++ entry (cached): `levels-cpp`'s three
/// components at three rates, one derived level each, run as worker threads
/// over one executor by `nros_board_native_run_levels_in`.
pub fn build_native_workspace_cpp_levels_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_LEVELS_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-cpp-native-levels", "levels-cpp", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// phase-162 W2 -- RFC-0002 S1 on levels (cached): `levels-cpp`'s
/// `linux_s1` image, a 1 kHz critical loop and S1's 5 ms telemetry on two
/// derived levels.
pub fn build_native_workspace_cpp_levels_s1_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_LEVELS_S1_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-levels-s1",
                "levels-cpp",
                "linux_s1_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-162 W2 -- the S1 negative control (cached): `linux_s1_flat`, the
/// same two nodes on one authored sched task.
pub fn build_native_workspace_cpp_levels_s1_flat_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_LEVELS_S1_FLAT_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-levels-s1-flat",
                "levels-cpp",
                "linux_s1_flat_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-162 W1 -- a spawned level past its SCHED_DEADLINE budget (cached):
/// `linux_budget`, 10 ms of CPU per release against 2 ms per 10 ms.
pub fn build_native_workspace_cpp_levels_budget_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_LEVELS_BUDGET_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-levels-budget",
                "levels-cpp",
                "linux_budget_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 272 W3 (RFC-0047, issue 0124) — the rclcpp-shape 2-sched-task realtime workspace
/// entry (cached). Same sched task config as realtime-cpp (ctrl_node 10 ms high,
/// telem_node 100 ms low) but components are IS-A-node `nros::Node` subclasses
/// subclasses (SHAPE rclcpp). Sched task binding via the W2-seeded `node_name →
/// sched_context` table — the runtime proof that #124 is dissolved.
/// Consumed by tests/realtime_sched_tasks_cpp_rclcpp_e2e.rs.
pub fn build_native_workspace_cpp_rclcpp_realtime_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_RCLCPP_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-realtime-rclcpp",
                "realtime-cpp",
                // The manifest row declares `linux_rclcpp_entry` and the
                // manifest is the SSoT (issue 0411). This named the sibling
                // `linux_entry` — a real package, but the CONFIGURE-shape one,
                // not the rclcpp shape this fixture exists to cover. The
                // mismatch makes the fixture read "not built" forever: the
                // builder produces what the manifest says and the resolver
                // looks for something else.
                "linux_rclcpp_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 273 W4 (RFC-0047) — the sub-node 2-group realtime workspace entry (cached).
/// ONE `subnode_pkg::SubNode` (IS-A Node) declares two callback groups
/// in code ("ctrl" 10 ms, "telem" 100 ms); `system.toml group_tasks` maps them to
/// the "high" and "low" sched tasks. The entry emits `bind_group_sched` for BOTH groups of
/// the SAME node before construction — proving per-group binding (the capability the
/// per-node-name table cannot express). Consumed by tests/realtime_subnode_cpp_e2e.rs.
pub fn build_native_workspace_cpp_subnode_realtime_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_SUBNODE_REALTIME_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-realtime-subnode",
                "realtime-cpp",
                // The manifest row declares `entry = "linux_subnode_entry"`,
                // and the workspace builds three entries side by side
                // (`linux_entry`, `linux_rclcpp_entry`, `linux_subnode_entry`)
                // — so naming the wrong one here resolves to a real binary's
                // NEIGHBOUR and the cell skips forever. issue 0411's class,
                // caught by the guard this call sits under.
                "linux_subnode_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 273 W4 (RFC-0047) — the sub-node portability workspace entry (cached).
/// The `subnode_pkg::SubNode` component is IDENTICAL to the sub-node fixture
/// but this workspace uses "fast"/"bulk" sched task names instead of "high"/"low" — no
/// package change. Proves RFC-0047 portability: a group-using package can be
/// redeployed with different sched task names by changing only `system.toml`.
/// Consumed by tests/realtime_subnode_cpp_portable_e2e.rs.
pub fn build_native_workspace_cpp_subnode_portable_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_SUBNODE_PORTABLE_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-cpp-native-realtime-subnode-portable",
                "realtime-cpp",
                "linux_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 Track C — the robot1 (talker) per-host C++ multihost entry (cached).
pub fn build_native_workspace_cpp_entry_robot1() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_ENTRY_ROBOT1_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-cpp-native-robot1", "cpp", "linux_robot1_entry")
        })
        .map(|p| p.as_path())
}

/// phase-263 Track C — the robot2 (listener) per-host C++ multihost entry (cached).
pub fn build_native_workspace_cpp_entry_robot2() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_CPP_ENTRY_ROBOT2_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-cpp-native-robot2", "cpp", "linux_robot2_entry")
        })
        .map(|p| p.as_path())
}

/// Native mixed C/C++ workspace Entry pkg fixture.
pub fn build_native_workspace_mixed_entry() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_ENTRY_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry("workspace-mixed-native", "mixed", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// phase-263 Track C — the robot1 (C talker + Rust heartbeat) per-host mixed entry.
pub fn build_native_workspace_mixed_entry_robot1() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_ENTRY_ROBOT1_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-mixed-native-robot1",
                "mixed",
                "linux_robot1_entry",
            )
        })
        .map(|p| p.as_path())
}

/// phase-263 Track C — the robot2 (C++ listener) per-host mixed entry.
pub fn build_native_workspace_mixed_entry_robot2() -> TestResult<&'static Path> {
    NATIVE_WORKSPACE_MIXED_ENTRY_ROBOT2_BINARY
        .get_or_try_init(|| {
            build_workspace_cmake_entry(
                "workspace-mixed-native-robot2",
                "mixed",
                "linux_robot2_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Phase 118 — collapsed-shape native C talker, RMW-parametrized.
///
/// Returns the prebuilt binary for the named RMW. The fixture build
/// chain (`just linux build-fixtures`) configures + builds
/// `examples/linux/c/talker/` once per RMW into separate
/// `build-{zenoh,dds,xrce}/` dirs.
pub fn build_native_c_talker_rmw(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_CELL: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_CELL: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONEDDS_CELL: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_CELL,
        Rmw::Xrce => &XRCE_CELL,
        Rmw::Cyclonedds => &CYCLONEDDS_CELL,
    };
    cell.get_or_try_init(|| build_example_cmake_rmw("linux/c/talker", "c_talker", rmw))
        .map(|p| p.as_path())
}

/// Phase 131.B — resolve a prebuilt test-fixture / bench binary that lives
/// under `packages/testing/nros-{tests/bins,bench,smoke}/<crate>/`.
///
/// `crate_subpath` is the path *under* `packages/testing/` (e.g.
/// `"nros-tests/bins/cdr-roundtrip-qemu"`).
pub fn build_test_fixture(
    crate_subpath: &str,
    binary_name: &str,
    target: Option<&str>,
) -> TestResult<PathBuf> {
    // #156 — NuttX Rust fixtures are ALWAYS built at the carve-out profile (see
    // `nros_cargo_profile::NUTTX_RUST_PROFILE` for the miscompile it dodges), so
    // this resolver must look where the BUILDER wrote rather than where the
    // ambient profile would put it. Before the constant existed, the two
    // disagreed and a fresh, working image read as stale/absent.
    let profile = match target {
        Some("armv7a-nuttx-eabihf") => nros_cargo_profile::NUTTX_RUST_PROFILE,
        _ => return build_test_fixture_at_profile(crate_subpath, binary_name, target, None),
    };
    build_test_fixture_at_profile(crate_subpath, binary_name, target, Some(profile))
}

/// [`build_test_fixture`] with the builder's profile named EXPLICITLY.
///
/// phase-340 P2 — the FreeRTOS QEMU carve-out
/// (`nros_cargo_profile::FREERTOS_QEMU_PROFILE`) cannot be inferred from the
/// target triple the way the NuttX one can: `thumbv7m-none-eabi` is shared with
/// the bare-metal MPS2 bins, which build at the ambient profile. Rather than
/// guess from the crate path, the caller that knows the carve-out says so —
/// there is exactly one such caller today
/// ([`build_logging_smoke_freertos_mps2`]), and `just freertos build-fixtures`
/// passes the same constant to the builder via `NROS_CARGO_PROFILE`.
///
/// `profile = None` means the ambient profile.
pub fn build_test_fixture_at_profile(
    crate_subpath: &str,
    binary_name: &str,
    target: Option<&str>,
    profile: Option<&str>,
) -> TestResult<PathBuf> {
    let root = project_root();
    let crate_dir = root.join(format!("packages/testing/{}", crate_subpath));

    if !crate_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Test fixture crate directory not found: {}",
            crate_dir.display()
        )));
    }

    let profile_dir = match profile {
        Some(p) => nros_cargo_profile::target_dir(p),
        None => cargo_target_profile_dir(),
    };
    let rel = PathBuf::from(match target {
        Some(target) => format!("{target}/{profile_dir}/{binary_name}"),
        None => format!("{profile_dir}/{binary_name}"),
    });

    // issue 0517 step 3, second funnel. `build_example` grew this guard; this —
    // its `packages/testing/` sibling — did not, and step 3's "0 multi-row
    // leaves left on the path route" was measured over the migrated funnel only.
    // `nros-bench/stress-zenoh` was reached through here and IS a two-row leaf
    // (plain + `NROS_SUBSCRIBER_BUFFER_BYTES=8192`), so with the `target_dir`
    // column deleted both rows share `<dir>/target`, `groups::attribute` calls
    // that ambiguous and declines to redirect, and this funnel resolved the
    // un-redirected leaf path — where a pre-group build had left a binary. All
    // five `large_msg` zenoh tests read that museum artifact and reported STALE
    // while the freshly built one sat in `build/cargo-fixtures/<slug>`.
    //
    // MULTI-row, not `leaf_has_rows`: see `groups::leaf_is_multi_row` for why
    // the wider predicate would break the sole-row leaves reached from here.
    let leaf = format!("packages/testing/{crate_subpath}");
    if crate::fixtures::groups::leaf_is_multi_row(&leaf) {
        let row = crate::fixtures::groups::select_row(
            &leaf,
            &crate::fixtures::groups::FixtureVariant::plain(),
        )?;
        return require_prebuilt_row_binary_fresh(row, &rel);
    }
    let binary_path = crate_dir.join("target").join(&rel);

    // phase-278 W2 — `bins/` fixtures are cargo binaries and carry a `.d`
    // dep-info file, so the same rust staleness probe applies.
    require_prebuilt_binary_fresh(&binary_path)
}

/// Phase 226.D — resolve a prebuilt standalone Rust fixture that builds into
/// the shared fixture target dir, for a caller that knows a PLATFORM and a
/// binary name but no manifest row.
///
/// `platform` selects the group, `triple` is the cross target the leaf's
/// `.cargo/config.toml [build] target` puts in the path, `binary_name` is the
/// Cargo `[[bin]]` name; the binary lands at
/// `build/cargo-fixtures/<group>/<triple>/<profile>/<binary_name>`.
///
/// phase-340 B2 — the group now comes from
/// [`crate::fixtures::groups::sole_group_dir`] instead of a hardcoded
/// `cargo-fixtures/<platform>`, which is what made this the DEFAULT-group-only
/// resolver `check-fixture-groups`'s A2 arm was blocking migrations on. Two
/// consequences, both deliberate:
///
/// * the Rust-side mirror of `NROS_FIXTURE_SHARED_PLATFORMS` is GONE.
///   Eligibility is decided once, by the shell, and arrives per row in the
///   export — a mirror of an eligibility list is the #393 class, and this one
///   had already been reduced from a hardcoded `match` to a duplicated env read
///   without removing the duplication.
/// * a platform with MORE than one group is an error here rather than a silent
///   answer for the default group. Such a platform's resolvers must route
///   through a leaf artifact path (the two `build_example*` funnels and their
///   ~30 inline siblings all do), because only the path names the row and hence
///   the variant. `linux` will have seven groups.
fn require_shared_fixture_binary(
    platform: &str,
    triple: &str,
    binary_name: &str,
) -> TestResult<PathBuf> {
    // Issue 1684 — a shared group dir (`build/cargo-fixtures/<platform>`)
    // attributes to no single ROW (`lane::attribute_path` answers `None` for
    // it, and must keep doing so — an ambiguous match never skips), so the
    // row-level lane skip in `require_prebuilt_binary_fresh` cannot fire here.
    // But the group's PLATFORM is known: a run whose lane selects no
    // coordinate on it never built the group, and that is deselection, not a
    // missing fixture. A lane that DOES select the platform falls through to
    // the presence/freshness check, so an absent in-lane binary still fails
    // hard (issue 0584). Measured: five baremetal images read "MISSING for an
    // in-lane coordinate" in a tier-1 run that selects no baremetal coordinate.
    shared_group_lane_check(platform, binary_name, crate::fixtures::lane::run_coords())?;
    let target_dir = crate::fixtures::groups::sole_group_dir(platform)?;
    let binary_path = target_dir.join(format!(
        "{triple}/{}/{}",
        cargo_target_profile_dir(),
        binary_name
    ));
    require_prebuilt_binary_fresh(&binary_path)
}

/// The lane half of [`require_shared_fixture_binary`], with the run's
/// coordinates supplied rather than read, so both arms are testable in one
/// binary (issue 1313's shape). `None` = un-narrowed run = no skip.
///
/// Panics as a `[SKIPPED:lane]` when the lane selects no coordinate on the
/// group's platform. An unknown token is an error, never a silent pass: a
/// typo'd platform would otherwise skip every test that reaches it.
fn shared_group_lane_check(
    platform: &str,
    binary_name: &str,
    coords: Option<&std::collections::BTreeSet<crate::fixtures::lane::Coord>>,
) -> TestResult<()> {
    let Some(coords) = coords else {
        return Ok(());
    };
    let Some(id) = crate::matrix::PlatformId::from_fixture_token(platform) else {
        return Err(crate::TestError::BuildFailed(format!(
            "shared fixture group `{platform}` names no matrix platform token"
        )));
    };
    let label = format!("the shared `{platform}` fixture `{binary_name}`");
    if let Some(reason) = crate::fixtures::lane::skip_reason_for_platforms(&[id], &label, coords) {
        crate::lane_skip!("{reason}");
    }
    // Issue 1874 -- the lane DOES select this platform, but not necessarily
    // this binary's row. The build narrows per ROW coordinate, so a tier-2
    // build that selects `baremetal,c,zenoh` builds the C rows and not the Rust
    // or C++ ones; asking only "is the platform in the lane" then failed every
    // out-of-lane binary in the shared dir as "MISSING for an in-lane
    // coordinate" (15 of tier 2's 21 reds). The binary's NAME attributes it to
    // its row; exactly one producing row skips by that row's coordinate, and
    // anything else keeps failing closed.
    if let [row] = crate::fixtures::lane::rows_producing_binary(platform, binary_name).as_slice()
        && let Some(reason) =
            crate::fixtures::lane::skip_reason_for_coord(&row.coord, &label, coords)
    {
        crate::lane_skip!("{reason}");
    }
    Ok(())
}

/// Phase 226.D — `baremetal` (`thumbv7m-none-eabi`) shared-fixture
/// binary resolver.
fn require_qemu_baremetal_fixture(binary_name: &str) -> TestResult<PathBuf> {
    require_shared_fixture_binary("baremetal", "thumbv7m-none-eabi", binary_name)
}

/// Build native-rs-talker (cached). phase-277 W3.a: the default-target talker
/// fixture is now the PLAIN talker build (the parameterised variant moved to
/// the `param-chatter-talker` bin — see [`build_native_param_talker`]).
pub fn build_native_talker() -> TestResult<&'static Path> {
    NATIVE_TALKER_BINARY
        .get_or_try_init(|| build_example("linux/rust/talker", "talker", None, None))
        .map(|p| p.as_path())
}

/// Resolve the prebuilt `param-chatter-talker` fixture (cached).
///
/// phase-277 W3.a: was `examples/linux/rust/talker --features param-services`
/// (the default-target talker build); now a dedicated bin
/// (`packages/testing/nros-tests/bins/param-chatter-talker`) with the
/// parameter services baked. Same behavior: registers the REP-2002 parameter
/// services, declares `start_value`, logs `Counter start value: N`, publishes
/// Int32 on /chatter every 1 s. Consumed by tests/params.rs.
pub fn build_native_param_talker() -> TestResult<&'static Path> {
    static NATIVE_PARAM_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NATIVE_PARAM_TALKER_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/param-chatter-talker",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/param-chatter-talker"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Resolve the prebuilt `param-two-node-talker` fixture (cached).
///
/// phase-426 W6 — the two-node parameter image
/// (`packages/testing/nros-tests/bins/param-two-node-talker`). One executor,
/// nodes `alpha` and `beta`, both declaring `rate` with different values, plus
/// a step-constrained `stepped` on `alpha` alone; a third node, `bulk`, holds
/// issue 2639's 70 `bulk.pNN` parameters. Registers the REP-2002
/// parameter services, which W3 publishes once PER NODE, and logs one
/// [`crate::output::PARAM_SERVICE_NODE_PREFIX`] line per registered FQN once
/// the first spin has reconciled them. Consumed by
/// tests/params_per_node_interop.rs.
pub fn build_native_param_two_node_talker() -> TestResult<&'static Path> {
    static NATIVE_PARAM_TWO_NODE_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NATIVE_PARAM_TWO_NODE_BINARY
        .get_or_try_init(|| {
            // issue 1268 — not `select_sole_row`: the leaf has TWO rows (the
            // Cyclone sibling below), and the sole-row selector refuses a
            // multi-row leaf rather than guessing.
            //
            // issue 1620 — the two builders select by the same rule. Issue 1305:
            // that rule is the IMAGE now (`linux` / `linux_cyclonedds` in the
            // leaf's `system.toml`), which `select_rmw_row` reaches from an RMW.
            // phase-531 W7 — a one-package workspace whose images build the
            // OWNED entry (RFC-0071 D19).
            let dir = "packages/testing/nros-tests/bins/param-two-node-talker";
            migrated_leaf_binary(
                dir,
                crate::fixtures::Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// The same two-node image built for CYCLONE (issue 1268 / phase-444 W6).
///
/// Row `param-two-node-talker-cyclone`: `no_default_features` + `rmw-cyclonedds`,
/// its own `target_dir` because the two rows differ only in features and a shared
/// cargo dir would thrash the dependency chain between them.
///
/// Its reason for existing is that the zenoh sibling cannot answer the question:
/// Cyclone creates a service only if its request and reply types have a
/// registered descriptor, nothing registered `rcl_interfaces`, and so every
/// parameter service failed to create with UNSUPPORTED while the zenoh cell
/// stayed green.
pub fn build_native_param_two_node_talker_cyclonedds() -> TestResult<&'static Path> {
    static NATIVE_PARAM_TWO_NODE_CYCLONE_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NATIVE_PARAM_TWO_NODE_CYCLONE_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — a one-package workspace whose images build the
            // OWNED entry (RFC-0071 D19).
            let dir = "packages/testing/nros-tests/bins/param-two-node-talker";
            migrated_leaf_binary(
                dir,
                crate::fixtures::Rmw::Cyclonedds,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// phase-556 W17 — the two-node parameter image on XRCE-DDS
/// (`[image.linux_xrce]`, row `param-two-node-talker-xrce`), for the `ros2
/// param` parity queries against an Agent's graph.
pub fn build_native_param_two_node_talker_xrce() -> TestResult<&'static Path> {
    static NATIVE_PARAM_TWO_NODE_XRCE_BINARY: OnceCell<PathBuf> = OnceCell::new();
    NATIVE_PARAM_TWO_NODE_XRCE_BINARY
        .get_or_try_init(|| {
            let dir = "packages/testing/nros-tests/bins/param-two-node-talker";
            migrated_leaf_binary(
                dir,
                crate::fixtures::Rmw::Xrce,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// Issue 2492 — the two-node image with a liveliness pool of 4
/// (`[image.linux_short_liveliness]`, row
/// `param-two-node-talker-short-liveliness`), too small for its ~18 tokens, so
/// a run exhausts the pool. Consumed by
/// tests/hosted_pool_exhaustion_console.rs.
pub fn build_native_param_two_node_talker_short_liveliness() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            let dir = "packages/testing/nros-tests/bins/param-two-node-talker";
            migrated_leaf_binary(
                dir,
                crate::fixtures::Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Image("linux_short_liveliness"),
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// Resolve the prebuilt `int32-sink` fixture (cached).
///
/// phase-277 W4: was `examples/linux/rust/listener` with its `NROS_SUB_TOPIC`
/// escape hatch; the example flipped to the official `std_msgs/String` chatter
/// (`I heard: [Hello World: N]`), so the generic Int32 side-topic observer
/// moved to a dedicated bin (`packages/testing/nros-tests/bins/int32-sink`).
/// Subscribes to `NROS_SUB_TOPIC` (default `/chatter`) typed `std_msgs/Int32`
/// and prints `Received: N`
/// ([`crate::output::INT32_LISTENER_LOG_PREFIX`]) per message.
/// phase-338 W3 — resolved PER RMW. The bin was hardcoded to zenoh, which is
/// why the zenoh->xrce declarative bridge e2e still drove the EXAMPLE with a
/// test-only ~~`NROS_SUB_TYPE=int32`~~ switch; it now carries the same
/// `rmw-{zenoh,xrce}` axis the examples do.
///
/// issue 0449 — cyclonedds joined them, which is what let
/// `examples/linux/c/listener` drop its ~~`NROS_SUB_TYPE`~~ type switch: the
/// zenoh->cyclonedds bridge e2e was the last caller that needed an Int32
/// listener speaking a transport this bin could not.
/// phase-381 — resolve the prebuilt `graph-probe` fixture (cached).
///
/// Prints the ROS graph as the node sees it, so `graph_interop.rs` can compare
/// that against `ros2 node list`. Zenoh only for now: it is the backend whose
/// twelve graph slots are filled, and the one issue 0903 was measured against.
pub fn build_graph_probe() -> TestResult<&'static Path> {
    build_graph_probe_rmw(Rmw::Zenoh)
}

/// The graph probe built against `rmw` — phase-381 step 2.
///
/// Per-RMW because Cyclone's `ros_discovery_info` READER had never been run
/// against a live peer, and zenoh's path is the reason that matters: every unit
/// test passed while the feature did not work at all (issue 0903). One cell per
/// backend, one binary per cell.
pub fn build_graph_probe_rmw(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONE_BIN: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        Rmw::Cyclonedds => &CYCLONE_BIN,
        // Issue 2110 / 2106 — XRCE reads node names (and nothing else) from
        // `ros_discovery_info`, and its publisher GID is asked live through
        // the probe's `GRAPH_PROBE_GID` mode.
        Rmw::Xrce => &XRCE_BIN,
    };
    cell.get_or_try_init(|| {
        // phase-531 W7 — a one-package workspace whose images build the
        // OWNED entry (RFC-0071 D19).
        let dir = "packages/testing/nros-tests/bins/graph-probe";
        migrated_leaf_binary(dir, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// GitHub #7091 -- resolve the prebuilt `async-service-client` image: a client
/// whose replies arrive in a callback and its servers, on one level, with each
/// client's timeout declared in the contract. Zenoh only.
pub fn build_async_service_client() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    BIN.get_or_try_init(|| {
        let dir = "packages/testing/nros-tests/bins/async-service-client";
        // GitHub #7437 -- the leaf also has a `freertos` image row, so the
        // host row is picked by its image.
        migrated_leaf_binary(
            dir,
            Rmw::Zenoh,
            crate::fixtures::migrated_leaf::LeafVariant::Image("linux"),
        )
        .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// GitHub #6840 — resolve the prebuilt `nested-action-server` fixture: a
/// `test_msgs/action/NestedMessage` server on `/nested` that completes every
/// goal with known non-zero values, for `ros2_action_layout_e2e.rs`'s
/// stock-client cells. Zenoh and Cyclone only — one row per backend.
pub fn build_nested_action_server(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONE_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        Rmw::Cyclonedds => &CYCLONE_BIN,
        other => {
            return Err(TestError::BuildFailed(format!(
                "nested-action-server has no {other:?} fixture build"
            )));
        }
    };
    cell.get_or_try_init(|| {
        let dir = "packages/testing/nros-tests/bins/nested-action-server";
        migrated_leaf_binary(dir, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// GitHub #6840 — resolve the prebuilt `nested-action-client` fixture: sends
/// one `test_msgs/action/NestedMessage` goal to `/nested` and prints the decoded
/// result on a `NESTED_RESULT` line (`output::NESTED_RESULT_PREFIX`), for
/// `ros2_action_layout_e2e.rs`'s stock-server cells. Zenoh and Cyclone only.
pub fn build_nested_action_client(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONE_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        Rmw::Cyclonedds => &CYCLONE_BIN,
        other => {
            return Err(TestError::BuildFailed(format!(
                "nested-action-client has no {other:?} fixture build"
            )));
        }
    };
    cell.get_or_try_init(|| {
        let dir = "packages/testing/nros-tests/bins/nested-action-client";
        migrated_leaf_binary(dir, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// phase-433 W6 — resolve the prebuilt `advertised-state-probe` fixture.
///
/// Holds a Cyclone publisher and subscription open and prints what the
/// matched-count, GID, actual-QoS and serialization-format slots say about
/// them, so `advertised_state_interop.rs` can put the same questions to a live
/// ROS 2 peer.
///
/// No `rmw` parameter, unlike [`build_graph_probe_rmw`]: Cyclone is the only
/// backend that fills any of those slots, so there is one row and one binary.
/// A zenoh build would assert against NULL pointers.
///
/// `select_sole_row` and NOT `select_row(FixtureVariant::rmw(..))`, and the
/// difference is why this cell could never run. The variant selector asks for
///
///   Selector { rmw: "cyclonedds", features: "rmw-cyclonedds", no_default_features: true }
///
/// because that is the shape the graph-probe rows have — but this crate has no
/// `[features]` table at all. It path-deps `nros-rmw-cyclonedds-sys` directly,
/// which is what its own manifest comment means by "exactly one coordinate".
/// So the row is correct and the SELECTOR was wrong, and the two are plausible
/// in isolation: `select_row` reported `no [[fixture]] row … with Selector`,
/// which reads as a missing row.
///
/// Every case then resolved to `[SKIPPED] fixture not built`, and bare
/// `cargo nextest` renders a `skip!` panic as FAILED — so the cell read as
/// three live failures against a peer it never reached. Found on its first run
/// (phase-433, 2026-09-08); adding the feature to the row instead fails with
/// `the package 'advertised-state-probe' does not contain this feature`.
///
/// **This recurred, one function down.** `build_qos_event_probe` made the same
/// selector mistake and its cell could never run either, found on ITS first run
/// (2026-09-12). So the rule, rather than the anecdote: the variant follows the
/// LEAF's manifest, not the caller's habit — `FixtureVariant::rmw` only for a
/// crate that has an `rmw-*` feature axis, `platform_rmw` for a row that names
/// an `rmw` and no features, and `select_sole_row` where the leaf has one row.
pub fn build_advertised_state_probe() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    BIN.get_or_try_init(|| {
        let row = crate::fixtures::groups::select_sole_row(
            "packages/testing/nros-tests/bins/advertised-state-probe",
        )?;
        let profile = cargo_target_profile_dir();
        let rel = PathBuf::from(format!("{profile}/advertised-state-probe"));
        require_prebuilt_row_binary_fresh(row, &rel)
    })
    .map(|p| p.as_path())
}

/// phase-433 W6 — resolve the prebuilt `qos-event-probe` fixture (cached).
///
/// Registers `on_liveliness_changed` on a raw `/chatter` subscription and
/// prints every QoS status event it observes, so `qos_event_interop.rs` can
/// assert one FIRED against a stock `demo_nodes_cpp` talker.
///
/// Zenoh only, and no `_rmw` sibling — unlike `build_graph_probe_rmw`, which is
/// per-backend because both backends fill the graph slots. Here they do not:
/// cyclonedds leaves `subscription_event_init` / `publisher_event_init` NULL,
/// and the `*_take_event` pair it does implement has no caller in the tree
/// outside its own C++ unit test. A Cyclone build of this probe would exit 3
/// ("backend declined") on every host, which is a fact about the vtable that a
/// live peer adds nothing to. It is recorded as a `CarveOut` cell in
/// `interop::CELLS` instead.
///
/// `platform_rmw` and NOT `rmw`, and the difference is why this cell could never
/// run — the same mistake `build_advertised_state_probe` above records against
/// itself, made again one function later. `FixtureVariant::rmw` asks for
///
///   Selector { rmw: "zenoh", features: "rmw-zenoh", no_default_features: true }
///
/// which is the shape a leaf with an `rmw-*` FEATURE axis has. This crate has no
/// `[features]` table at all — the row is a plain `rmw = "zenoh"` with default
/// features — so the selector matched nothing and every run of the cell died at
/// `no [[fixture]] row … with Selector {…}` before reaching a peer. Measured
/// 2026-09-12, the first time anything aimed `qos_event_interop` at a live ROS 2
/// host; `native-qos-event-rust-zenoh-r2n` had never produced a verdict, and
/// this is why.
pub fn build_qos_event_probe() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    BIN.get_or_try_init(|| {
        let row = crate::fixtures::groups::select_row(
            "packages/testing/nros-tests/bins/qos-event-probe",
            &crate::fixtures::groups::FixtureVariant::platform_rmw(Rmw::Zenoh),
        )?;
        let profile = cargo_target_profile_dir();
        let rel = PathBuf::from(format!("{profile}/qos-event-probe"));
        require_prebuilt_row_binary_fresh(row, &rel)
    })
    .map(|p| p.as_path())
}

pub fn build_int32_sink_rmw(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_BIN: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONE_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        Rmw::Xrce => &XRCE_BIN,
        Rmw::Cyclonedds => &CYCLONE_BIN,
    };
    cell.get_or_try_init(|| {
        // phase-531 W7 — a one-package workspace whose images build the
        // OWNED entry (RFC-0071 D19).
        let dir = "packages/testing/nros-tests/bins/int32-sink";
        migrated_leaf_binary(dir, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// phase-425 W5 — the `/clock` publisher, the simulator half of the sim-time
/// pair. Cyclone only: zenoh needs a router that ships with ROS, and this
/// fixture exists to DEMONSTRATE simulated time on a host that may have none.
pub fn build_sim_clock_publisher() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    // phase-531 W7 — a one-package workspace whose images build the OWNED
    // entry `src/sim-clock-publisher` (RFC-0071 D19).
    BIN.get_or_try_init(|| {
        const DIR: &str = "packages/testing/nros-tests/bins/sim-clock-publisher";
        migrated_leaf_binary(
            DIR,
            Rmw::Cyclonedds,
            crate::fixtures::migrated_leaf::LeafVariant::Plain,
        )
        .unwrap_or_else(|| Err(not_migrated(DIR)))
    })
    .map(|p| p.as_path())
}

/// phase-425 W5 — the node half: `use_sim_time` true, one ROS-time timer and
/// one wall timer of the same period.
pub fn build_sim_clock_listener() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    // phase-531 W7 — a one-package workspace whose images build the OWNED
    // entry `src/sim-clock-listener` (RFC-0071 D19).
    BIN.get_or_try_init(|| {
        const DIR: &str = "packages/testing/nros-tests/bins/sim-clock-listener";
        migrated_leaf_binary(
            DIR,
            Rmw::Cyclonedds,
            crate::fixtures::migrated_leaf::LeafVariant::Plain,
        )
        .unwrap_or_else(|| Err(not_migrated(DIR)))
    })
    .map(|p| p.as_path())
}

/// Phase 574 W2 -- the large-message probe (`bins/large-msg`), one image per
/// RMW, each sized for the largest payload the matrix runs on that backend.
pub fn build_large_msg_probe(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_BIN: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONE_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        Rmw::Xrce => &XRCE_BIN,
        Rmw::Cyclonedds => &CYCLONE_BIN,
    };
    cell.get_or_try_init(|| {
        let dir = "packages/testing/nros-tests/bins/large-msg";
        migrated_leaf_binary(dir, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// The zenoh build — the default for every caller that does not care.
pub fn build_int32_sink() -> TestResult<&'static Path> {
    build_int32_sink_rmw(Rmw::Zenoh)
}

/// phase-482 W3 — resolve the prebuilt `int32-source` fixture (cached), the
/// publishing twin of [`build_int32_sink`].
///
/// Publishes `std_msgs/Int32` on every topic in `NROS_PUB_TOPICS`
/// (comma-separated) every `NROS_PUB_PERIOD_MS` and prints `Published: N`
/// ([`crate::output::INT32_TALKER_LOG_PREFIX`]). Zenoh only: it is the peer of
/// the `topic-state-monitor-port` cells, all of which run on zenoh.
pub fn build_int32_source() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    BIN.get_or_try_init(|| {
        // phase-531 W7 — a one-package workspace whose image builds the
        // OWNED entry (RFC-0071 D19).
        let dir = "packages/testing/nros-tests/bins/int32-source";
        migrated_leaf_binary(
            dir,
            Rmw::Zenoh,
            crate::fixtures::migrated_leaf::LeafVariant::Plain,
        )
        .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// Resolve the prebuilt concurrent Fibonacci action-server fixture for `rmw`
/// (cached per RMW).
///
/// phase-277 W5: was the example action-server's `NROS_ACTION_CONCURRENT`
/// escape hatch; the example slimmed to the official single-goal
/// `fibonacci_action_server` demo, so the concurrent-goals stress role moved
/// to a dedicated bin
/// (`packages/testing/nros-tests/bins/action-server-concurrent`, built
/// per-RMW into `target-zenoh/` / `target-xrce/`). Accepts + advances several
/// goals at once, draining get_result every spin.
pub fn build_action_server_concurrent(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        Rmw::Xrce => &XRCE_BIN,
        other => {
            return Err(TestError::BuildFailed(format!(
                "action-server-concurrent has no {other:?} fixture build"
            )));
        }
    };
    cell.get_or_try_init(|| {
        // RFC-0071 D19 (issue 2406) — a workspace now: one owned entry,
        // built per RMW image; the zenoh image also turns on the entry's
        // `zenoh-reply-slots` probe (issue 0902).
        const DIR: &str = "packages/testing/nros-tests/bins/action-server-concurrent";
        migrated_leaf_binary(DIR, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(DIR)))
    })
    .map(|p| p.as_path())
}

/// issue 0322 — the multi-goal client half of the `MAX_GOALS` stress pair.
/// Sends more concurrent goals than the server's `active_goals` table holds
/// and reports each acceptance verdict, so "full table rejects" can be
/// distinguished from "full table acknowledges and drops". Pair with
/// [`build_action_server_concurrent`], which holds goals across spins.
pub fn build_action_client_multigoal(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_BIN,
        other => {
            return Err(TestError::BuildFailed(format!(
                "action-client-multigoal has no {other:?} fixture build"
            )));
        }
    };
    cell.get_or_try_init(|| {
        // phase-531 W7 — a one-package workspace whose images build the
        // OWNED entry (RFC-0071 D19).
        let dir = "packages/testing/nros-tests/bins/action-client-multigoal";
        migrated_leaf_binary(dir, rmw, crate::fixtures::migrated_leaf::LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// rstest fixture that provides the multi-goal action-client binary (Zenoh).
#[rstest::fixture]
pub fn action_client_multigoal_binary() -> PathBuf {
    build_action_client_multigoal(Rmw::Zenoh)
        .require("action-client-multigoal (zenoh)")
        .to_path_buf()
}

/// rstest fixture that provides the concurrent action-server fixture binary
/// (Zenoh build).
#[rstest::fixture]
pub fn action_server_concurrent_binary() -> PathBuf {
    build_action_server_concurrent(Rmw::Zenoh)
        .require("action-server-concurrent (zenoh)")
        .to_path_buf()
}

/// rstest fixture that provides the concurrent action-server fixture binary
/// (XRCE build).
#[rstest::fixture]
pub fn xrce_action_server_concurrent_binary() -> PathBuf {
    build_action_server_concurrent(Rmw::Xrce)
        .require("action-server-concurrent (xrce)")
        .to_path_buf()
}

/// A `key=value` line a build-stage stamp records about the TOOL the build
/// consumed — `tool:nros=` (#185) and `tool:nros-launch-resolve=` (issue 1454).
///
/// One reader, because the two had drifted into one hand-rolled
/// `strip_prefix` each and a third was about to be written.
fn stamped_tool(stamp_text: &str, key: &str) -> Option<String> {
    stamp_text
        .lines()
        .find_map(|l| l.strip_prefix(key))
        .map(|v| v.trim().to_string())
}

/// Issue 2439 -- the in-tree CLI's source stamp over the sources on disk NOW,
/// through the ONE helper the west lane stamps with
/// (`scripts/build/codegen-fingerprint.sh`'s `nros_cli_source_stamp`), so the
/// value a build STAMPED and the value a test COMPARES cannot be computed two
/// ways (issue 1454's rule). Memoised: one spawn per test process.
fn cli_source_stamp_now() -> Option<&'static str> {
    static STAMP: OnceCell<Option<String>> = OnceCell::new();
    STAMP
        .get_or_init(|| {
            let root = project_root();
            let out = Command::new("bash")
                .arg("-c")
                .arg(r#"source "$1" && nros_cli_source_stamp "$2""#)
                .arg("nros-cli-source-stamp")
                .arg(root.join("scripts/build/codegen-fingerprint.sh"))
                .arg(&root)
                .output()
                .ok()?;
            if !out.status.success() {
                return None; // no in-tree CLI -- nothing to compare
            }
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        })
        .as_deref()
}

/// The launch-resolution toolchain on disk NOW, through the ONE ladder —
/// issue 1454.
///
/// Shells `scripts/build/launch-resolver-identity.sh` rather than asking
/// `nros-launch-resolve --version` here, so the value a build STAMPED and the
/// value a test COMPARES cannot be computed two ways. The file documents why
/// the identity is the `play_launch` commit and not a store path or a binary
/// hash. Memoised: one spawn per test process, not one per fixture.
fn launch_resolver_identity() -> Option<&'static str> {
    static IDENTITY: OnceCell<Option<String>> = OnceCell::new();
    IDENTITY
        .get_or_init(|| {
            let root = project_root();
            let out = Command::new("bash")
                .arg(root.join("scripts/build/launch-resolver-identity.sh"))
                .arg(&root)
                .output()
                .ok()?;
            if !out.status.success() {
                return None; // no resolver on this host — nothing to compare
            }
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        })
        .as_deref()
}

/// Issue 1454 — refuse a compile-check fixture baked by a DIFFERENT launch
/// parser than the one on disk.
///
/// `stage_tree` runs `nros sync`, which spawns `nros-launch-resolve` to turn
/// the staged bringup's launch tree into the SystemModel the build then bakes
/// into `run_plan.rs` / `nros-plan.json`. So a parser bump changes what these
/// fixtures contain — and nothing noticed: `nros-build` emits no
/// `rerun-if-changed` naming the resolver, and the freshness probe compares the
/// artifact against repo sources, which the resolver's identity is not. The
/// result was the worst shape a museum artifact can take: the fixture holds
/// REAL codegen evidence from the old parser, so the consuming test neither
/// skipped nor failed — it asserted, truthfully, that *some* parser once
/// produced a correct plan, and reported that as acceptance for a parser it
/// never ran.
///
/// Both unknowns are "cannot judge", never "stale":
///
/// * no `tool:nros-launch-resolve=` line — a stamp written before this existed,
///   or a row whose build ran no sync. The `.inputsig` signature
///   (`compile-check-signature.sh`) is what calls those stale, and one rebuild
///   gives the stamp a line;
/// * no resolver on this host — `require_west_fixture` makes the same choice
///   for a missing CLI, and for the same reason: a host that cannot ask the
///   question must not answer it.
fn require_stamped_launch_resolver(stamp: &Path, id: &str) -> TestResult<()> {
    // Same escape hatch every other freshness answer honours — "I built it
    // another way". Honoured HERE and not only in
    // `require_prebuilt_binary_fresh`, because this check runs first and a
    // bypass that half the ladder ignores is not a bypass.
    if std::env::var_os("NROS_SKIP_FIXTURE_CHECK").is_some() {
        return Ok(());
    }
    let Ok(text) = fs::read_to_string(stamp) else {
        return Ok(()); // missing stamp: the artifact check reports it
    };
    let Some(stamped) = stamped_tool(&text, "tool:nros-launch-resolve=") else {
        return Ok(());
    };
    let Some(current) = launch_resolver_identity() else {
        return Ok(());
    };
    if stamped == current {
        return Ok(());
    }
    Err(staleness::stale_error_custom(
        stamp,
        format!(
            "Compile-check fixture `{id}` is STALE — it was built with a DIFFERENT \
             launch parser than the one on disk now.\n  \
             baked by play_launch: {}\n  \
             on disk now:          {}\n\
             Its `run_plan.rs` / `nros-plan.json` are real codegen evidence from the \
             OLD parser, so asserting them would report acceptance for a parser \
             nobody is running (issue 1454).\n\
             Rebuild it:  NROS_FIXTURE_ID={id} bash scripts/build/compile-check-fixtures.sh\n  \
             stamp: {}",
            &stamped[..stamped.len().min(12)],
            &current[..current.len().min(12)],
            stamp.display(),
        ),
    ))
}

/// The platform a `[[compile_check_fixture]]` row is built for (issues 2510,
/// 2548): its stated `platform`, else `zephyr` for a `west-*` row, else
/// `linux`.
///
/// Read from `fixtures-manifest.py compile-check-platforms`, the same
/// `compile_check_platform` the BUILD narrows by (`list-compile-checks
/// --coords-from`) and the staleness probe requires by, so all three answer
/// "is this row in the lane?" with one computation and the rule has no second
/// spelling here.
fn compile_check_row_platform(id: &str) -> Option<String> {
    static ROWS: std::sync::OnceLock<std::collections::BTreeMap<String, String>> =
        std::sync::OnceLock::new();
    let rows = ROWS.get_or_init(|| {
        let root = crate::project_root();
        let out = std::process::Command::new("python3")
            .arg(root.join("scripts/build/fixtures-manifest.py"))
            .arg("compile-check-platforms")
            .current_dir(&root)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run fixtures-manifest.py compile-check-platforms");
        assert!(
            out.status.success(),
            "fixtures-manifest.py compile-check-platforms failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(i, p)| (i.to_string(), p.to_string()))
            .collect()
    });
    // `None` for an id with no manifest row: the px4 compile-checks
    // (`px4_bridge_ffi` and the companions) are built by the script's own px4
    // lane, not from the table, and their tests state their coordinate
    // themselves (`require_coord_in_lane`).
    rows.get(id).cloned()
}

/// Deselect a compile-check consumer whose row's platform this run's lane does
/// not hold (issues 2510, 2548). The build omits exactly those rows, so
/// without this the run would report the absent stamp as a failure.
fn require_compile_check_row_in_lane(id: &str) {
    let Some(token) = compile_check_row_platform(id) else {
        return;
    };
    let platform = crate::matrix::PlatformId::from_fixture_token(&token).unwrap_or_else(|| {
        panic!(
            "compile-check row `{id}` is built for platform `{token}`, which names no \
             test platform; fix the row in examples/fixtures.toml"
        )
    });
    crate::fixtures::lane::require_platform_in_lane(&[platform], id);
}

/// Resolve a build-stage "compile-check" fixture's `.compile-ok` stamp (issue
/// 0034). `scripts/build/compile-check-fixtures.sh` (run by
/// `build-test-fixtures`) stages the template, rewrites placeholders, runs
/// `cargo check`, and writes the stamp on success — so a test asserts the stamp
/// instead of running `cargo check` at run time. Absent ⇒ a failure in every
/// run (issue 1758) → run `build-test-fixtures`.
pub fn require_compile_check(id: &str) -> TestResult<PathBuf> {
    require_compile_check_row_in_lane(id);
    let stamp = build_dir(crate::kind::COMPILE_CHECK, &[id]).join(".compile-ok");
    require_stamped_launch_resolver(&stamp, id)?;
    require_prebuilt_binary_fresh(&stamp)
}

/// Resolve a build-stage build-fixture's binary (issue 0034). The build entries
/// in `compile-check-fixtures.sh` run `cargo build -p demo_entry`, producing a
/// runnable binary at `build/compile-check-fixtures/<id>/<rel>` (e.g.
/// `target/debug/demo_entry`) that a test executes. Sched-task-aware like
/// `require_compile_check`.
pub fn require_compile_check_bin(id: &str, rel: &str) -> TestResult<PathBuf> {
    require_compile_check_row_in_lane(id);
    let dir = build_dir(crate::kind::COMPILE_CHECK, &[id]);
    // issue 1454 — same stamp, same question. A build-fixture's BINARY is baked
    // from the same resolved SystemModel as its sibling `.compile-ok` row, so a
    // parser bump makes it a museum binary in exactly the same way.
    require_stamped_launch_resolver(&dir.join(".compile-ok"), id)?;
    require_prebuilt_binary_fresh(&dir.join(rel))
}

/// One compile's recorded verdict: its exit status and its output, verbatim.
#[derive(Debug, Clone)]
pub struct CompileOutcome {
    /// The compile's exit status (`-1` if the build stage recorded none).
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CompileOutcome {
    pub fn success(&self) -> bool {
        self.exit == 0
    }
}

/// A `cargo-check-verdict` / `cmake-configure-verdict` row's recorded verdict.
#[derive(Debug, Clone)]
pub struct CompileVerdict {
    /// The compile the row exists to record.
    pub outcome: CompileOutcome,
    /// The FIRST compile, for a row that compiles twice (rebuild tracking);
    /// `None` for every other row.
    pub prelude: Option<CompileOutcome>,
    /// The compiler a `cxx-compile-verdict` row resolved (`verdict.tool`): its
    /// path, or `absent` when no compiler for the row's target exists here —
    /// a recorded fact the TEST interprets (issue 1656). `None` for builders
    /// that record no tool.
    pub tool: Option<String>,
}

impl CompileVerdict {
    /// True when the build stage found no compiler for this row's target.
    pub fn tool_absent(&self) -> bool {
        self.tool.as_deref() == Some("absent")
    }
}

/// Resolve a build-stage **verdict** fixture (issue 1620).
///
/// A compile that MUST FAIL used to be the one standing exception to "no
/// compilation inside tests" — the test ran `cargo check` / `cmake -S` itself
/// and asserted the diagnostic. The build stage now runs that compile
/// (`scripts/build/compile-check-fixtures.sh`, builders `cargo-check-verdict` /
/// `cmake-configure-verdict`), records its exit status and output, and succeeds
/// whatever it said; this returns what it recorded. The ASSERTION stays in the
/// test, where it belongs.
///
/// Same resolution as every compile-check row — `.verdict` is the stamp, so a
/// missing one is a hard failure in a gated run (issue 0584: never a skip), a
/// stale one is STALE, and the launch-resolver identity is checked (issue 1454).
pub fn require_compile_verdict(id: &str) -> TestResult<CompileVerdict> {
    require_compile_check_row_in_lane(id);
    let dir = build_dir(crate::kind::COMPILE_CHECK, &[id]);
    let stamp = dir.join(".verdict");
    require_stamped_launch_resolver(&stamp, id)?;
    require_prebuilt_binary_fresh(&stamp)?;
    let read = |prefix: &str| -> TestResult<Option<CompileOutcome>> {
        let exit_path = dir.join(format!("{prefix}.exit"));
        let Ok(exit_text) = fs::read_to_string(&exit_path) else {
            return Ok(None);
        };
        let exit = exit_text.trim().parse::<i32>().map_err(|e| {
            TestError::BuildFailed(format!(
                "verdict fixture `{id}`: unparseable exit status in {}: {e}",
                exit_path.display()
            ))
        })?;
        let text = |ext: &str| fs::read_to_string(dir.join(format!("{prefix}.{ext}")));
        Ok(Some(CompileOutcome {
            exit,
            stdout: text("stdout").unwrap_or_default(),
            stderr: text("stderr").map_err(|e| {
                TestError::BuildFailed(format!(
                    "verdict fixture `{id}`: {prefix}.stderr unreadable: {e}"
                ))
            })?,
        }))
    };
    let outcome = read("verdict")?.ok_or_else(|| {
        TestError::BuildFailed(format!(
            "verdict fixture `{id}` has a stamp but no recorded verdict under {} — \
             rebuild it: NROS_FIXTURE_ID={id} bash scripts/build/compile-check-fixtures.sh",
            dir.display()
        ))
    })?;
    Ok(CompileVerdict {
        outcome,
        prelude: read("verdict.prelude")?,
        tool: fs::read_to_string(dir.join("verdict.tool"))
            .ok()
            .map(|t| t.trim().to_string()),
    })
}

/// Resolve a file inside a build-stage **cmake** fixture's persistent build dir
/// (issue 0034). `compile-check-fixtures.sh` cmake-configures + builds a C/C++
/// template into `build/cmake-fixtures/<id>/`, keeping generated TUs / link
/// sidecars / depfiles + the produced executable so a test can inspect / run /
/// `nm` them instead of running cmake at run time. The builder FAILS when a
/// selected row's cmake or C++ compiler is absent, and an absent fixture fails
/// the test in every run (issue 1758).
pub fn require_cmake_fixture(id: &str, rel: &str) -> TestResult<PathBuf> {
    // Issue 2548 — a cmake fixture is a `[[compile_check_fixture]]` row, so it
    // takes the row predicate the build and the staleness probe use. Without
    // it the threadx_linux merge shard, which builds no `linux` row, read every
    // Linux cmake template as a missing in-lane fixture.
    require_compile_check_row_in_lane(id);
    let dir = build_dir(crate::kind::CMAKE_FIXTURES, &[id]);
    // issue 1454 — a WORKSPACE template's cmake fixture is built by `nros sync`
    // + `nros build`, so it bakes a resolved SystemModel and is a function of
    // the parser that resolved it. The rows that configure a plain
    // `CMakeLists.txt` run no sync and carry no stamp, which reads as
    // unjudgeable rather than stale.
    require_stamped_launch_resolver(&dir.join(".compile-ok"), id)?;
    require_prebuilt_binary_fresh(&dir.join(rel))
}

/// [`require_cmake_fixture`] at the file its `[[compile_check_fixture]]` row
/// names as `output`.
///
/// Issue 2702 -- a workspace template's output sits under a `nros build`
/// coordinate (`build/<key>-<bringup>-<image>/cmake/...`). A test that restated
/// that path kept the old layout when the coordinate gained the image, and an
/// absent path reads as "not built", not as a moved one. The row is the one
/// place that spells it, and `check-cmake-build-dir-literals` refuses a second.
pub fn require_cmake_fixture_output(id: &str) -> TestResult<PathBuf> {
    let output = crate::fixtures::baked_locator::resolved_row(&crate::project_root(), id)
        .map_err(TestError::BuildFailed)?
        .and_then(|row| {
            row.get("output")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .ok_or_else(|| {
            TestError::BuildFailed(format!(
                "no [[compile_check_fixture]] row with id {id:?} and an `output` in \
                 examples/fixtures.toml"
            ))
        })?;
    require_cmake_fixture(id, &output)
}

/// Resolve a file inside a build-stage **zephyr west** fixture (issue 0041).
/// `scripts/build/west-fixtures.sh` `west build`s a zephyr bringup fixture into
/// `build/west-fixtures/<id>/`, keeping baked artifacts / CMakeCache / zephyr.exe
/// the test inspects instead of running west at run time. Out of a lane that
/// selects no Zephyr coordinate ⇒ deselected; in it, absent or stale ⇒ fails
/// (issue 1758).
pub fn require_west_fixture(id: &str, rel: &str) -> TestResult<PathBuf> {
    // Issue 1758 — every west fixture is a Zephyr build (`just zephyr
    // build-fixtures`), and its directory attributes to no manifest row, so the
    // row-level narrowing cannot see it. Ask the Zephyr SCOPE first: out of
    // lane deselects; in lane, an absent or stale fixture fails below. (This
    // was a host probe in `test-all` — no `west`, no Zephyr workspace ⇒ the
    // suites vanished from the run.)
    //
    // Issue 2548 — a west fixture is a `[[compile_check_fixture]]` row, so it
    // takes the row predicate every other compile-check row takes (its
    // platform is `zephyr`), the one the build and the staleness probe use.
    // The Zephyr setup SCOPE answered for more platforms than the build does.
    require_compile_check_row_in_lane(id);
    // Issue 2192 — per Zephyr line, as `nros_west_fixture_dir` writes it; keyed
    // by id alone, a 4.4 run read (and passed on) a 3.7 bake.
    let line = crate::zephyr::zephyr_line();
    let fixture_dir = build_dir(crate::kind::WEST_FIXTURES, &[&line, id]);

    // #185 (the #182 guard, west edition) — the bake is a function of the
    // `nros` CLI (the module hook runs `nros configure`; codegen runs it too),
    // so a fixture built with a different CLI is a museum bake even when every
    // source file looks current. The build script stamps the CLI's key into
    // `.compile-ok` and this compares it against the current one, failing loud
    // instead of soft-passing. A stamp without the key reads as stale (one
    // rebuild refreshes it). Which key: issue 2439, below.
    let stamp = fixture_dir.join(".compile-ok");
    // Issue 1627 — the STAMP is the build's verdict, not the file the test
    // reads. `west-fixtures.sh` wipes the dir, builds, and writes `.compile-ok`
    // only when the row's declared `output` (`build.ninja` for a
    // `west-configure` row) exists. The file a test inspects — `CMakeCache.txt`,
    // a baked `system_config.h` — is written BEFORE CMake's generate step, so
    // it survives a failed configure; resolving it with no stamp beside it
    // passed a test over a build the lane had counted FAILED. Absent stamp =
    // absent fixture, through the same tier-aware funnel as the artifact.
    require_prebuilt_binary(&stamp)?;
    // Issue 2439 -- the CLI key is its SOURCE STAMP, the same term the
    // lane's `.inputsig` hashes for these rows (issue 0196: build side and
    // test side watch one input), read through the same shell helper the lane
    // stamped with. It used to be the BINARY's sha256, which the lane's reuse
    // branch re-stamps whenever the signature matches -- and the signature
    // keyed only on the codegen fingerprint, so a CLI change to `nros
    // configure` / `nros build` was re-stamped as fresh and this check
    // vouched for a configure the current CLI could no longer produce.
    if let Ok(stamp_text) = fs::read_to_string(&stamp) {
        let stamped = stamped_tool(&stamp_text, "tool:nros-source-stamp=");
        let current = cli_source_stamp_now();
        let fresh = match (stamped.as_deref(), current) {
            (Some(stamped), Some(current)) => stamped == current,
            // No in-tree CLI to ask: can't judge -- let the artifact decide.
            (Some(_), None) => true,
            // A stamp written before this key existed: stale, one rebuild
            // gives it the line.
            (None, _) => false,
        };
        if !fresh {
            return Err(staleness::stale_error_custom(
                &fixture_dir.join(rel),
                format!(
                    "West fixture {id} is STALE -- built from other `nros` CLI sources \
                     (source stamp {} in the stamp, {} now).\n  stamp: {}\n\
                     Run `bash scripts/build/west-fixtures.sh` (or `just zephyr \
                     build-fixtures`) to rebuild.",
                    stamped.as_deref().unwrap_or("absent"),
                    current.unwrap_or("unknown"),
                    stamp.display()
                ),
            ));
        }
    }

    require_prebuilt_binary_fresh(&fixture_dir.join(rel))
}

/// Resolve the prebuilt `entry-poc` fixture (cached). Since phase-531 W7
/// (step-3 prep) `packages/testing/nros-tests/bins/entry-poc` is a one-package
/// workspace (`src/entry-poc` + `src/entry-poc_bringup`), and its image's
/// GENERATED entry (`nros::main!()` → native `BoardEntry::run`) is built by the
/// workspace fixture lane, row `linux-rust-zenoh-entry-poc`. Tests consume the
/// artifact instead of running `cargo build` at run time (issue 0034).
pub fn build_entry_poc() -> TestResult<&'static Path> {
    static ENTRY_POC_BINARY: OnceCell<PathBuf> = OnceCell::new();
    ENTRY_POC_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_generated_entry("linux-rust-zenoh-entry-poc", "linux_entry")
        })
        .map(|p| p.as_path())
}

/// Phase 118 — collapsed-shape native talker, RMW-parametrized.
///
/// Returns the prebuilt binary for the named RMW. Phase 220.C path B
/// retired the cmake/corrosion cyclonedds bridge; every RMW (incl.
/// Cyclone) now resolves to a pure-cargo `target-<rmw>/<profile>/talker`
/// binary produced by `just linux build-fixtures`. Cached per RMW so
/// repeated lookups in a nextest run avoid filesystem-stat overhead.
pub fn build_native_talker_rmw(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_CELL: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_CELL: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONEDDS_CELL: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_CELL,
        Rmw::Xrce => &XRCE_CELL,
        Rmw::Cyclonedds => &CYCLONEDDS_CELL,
    };
    cell.get_or_try_init(|| build_example_rmw("linux/rust/talker", "talker", rmw))
        .map(|p| p.as_path())
}

/// Phase 118 — collapsed-shape native listener, RMW-parametrized.
///
/// See `build_native_talker_rmw` — same pure-cargo path post-220.C.
pub fn build_native_listener_rmw(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH_CELL: OnceCell<PathBuf> = OnceCell::new();
    static XRCE_CELL: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONEDDS_CELL: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH_CELL,
        Rmw::Xrce => &XRCE_CELL,
        Rmw::Cyclonedds => &CYCLONEDDS_CELL,
    };
    cell.get_or_try_init(|| linux_pair_image("rust", "listener", rmw))
        .map(|p| p.as_path())
}

/// Phase 118 — generic native Rust example resolver. Cuts repetition
/// when the test only needs a single (case, rmw) tuple instead of the
/// pre-cached talker/listener wrappers.
pub fn build_native_rust_example_rmw(
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    build_example_rmw(&format!("linux/rust/{}", case), binary_name, rmw)
}

/// Phase 118 — generic native C example resolver. `case` is the
/// directory name under `examples/linux/c/` (talker, listener,
/// service-server, …); `binary_name` is the cmake target (e.g.
/// `c_talker`, `c_service_server`, …).
pub fn build_native_c_example_rmw(case: &str, binary_name: &str, rmw: Rmw) -> TestResult<PathBuf> {
    build_example_cmake_rmw(&format!("linux/c/{}", case), binary_name, rmw)
}

/// Phase 118 — generic native C++ example resolver. Mirror of the C
/// helper for `examples/linux/cpp/<case>/`.
pub fn build_native_cpp_example_rmw(
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    build_example_cmake_rmw(&format!("linux/cpp/{}", case), binary_name, rmw)
}

/// Phase 118.C — collapsed-shape ThreadX-RV64 Rust example resolver.
/// Zenoh uses the pure-cargo target dir; CycloneDDS uses the
/// CMake/Corrosion staticlib path added in Phase 175.B.
pub fn build_threadx_rv64_rust_example_rmw(
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    // phase-531 W7 — a one-package workspace keeps its CMakeLists and builds it
    // as each image's OWNED entry, so its rows name the binary there.
    if let Some(r) = migrated_leaf_binary_named(
        &format!("examples/rv-virt-threadx/rust/{case}"),
        rmw,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
        binary_name,
    ) {
        return r;
    }
    let root = project_root();
    let example_dir = root.join(format!("examples/rv-virt-threadx/rust/{}", case));
    if !example_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Example directory not found: {}",
            example_dir.display()
        )));
    }
    // phase-369 W4 — BOTH RMWs resolve through the cmake build dir.
    //
    // The zenoh arm used to fall through to `select_row()`, the CARGO row, because
    // the zenoh image was a cargo bin built from `src/main.rs`. W2/W3 moved it onto
    // the same cmake seam as cyclone and deleted that entry point, so the artifact
    // now lives at `<dir>/build-zenoh/<target>` exactly as cyclone's lives at
    // `<dir>/build-cyclonedds/<target>`. `Rmw::build_dir()` already spells both.
    // Both rows are `builder = "cmake"` now (cyclonedds since phase-344 W2, zenoh
    // since phase-369 W2), and `rmw.build_dir()` and `cmake_build_subdir`'s
    // default are the same expression, `build-<rmw>`.
    //
    // The cargo route that used to follow — `select_row()` plus a
    // `riscv64gc-unknown-none-elf/<profile>/<bin>` join — is DELETED rather than
    // left unreachable: after W3 there is no cargo bin to find, because
    // `src/main.rs` and the `[[bin]]` section are gone.
    let binary_path = example_dir.join(format!("{}/{}", rmw.build_dir(), binary_name));
    require_prebuilt_binary_fresh(&binary_path)
}

/// Phase 118.B.7 — collapsed-shape threadx-linux C / C++ example resolver.
pub fn build_threadx_linux_cmake_example_rmw(
    lang: &str,
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    build_example_cmake_rmw(
        &format!("threadx-linux/{}/{}", lang, case),
        binary_name,
        rmw,
    )
}

/// Phase 168.1 — collapsed-shape Zephyr Rust example resolver.
///
/// Zephyr west builds drop the artifact at
/// `<zephyr_build_root>/build-<lang>-<case>-<rmw>/zephyr/zephyr.exe` (not
/// inside the example dir), so this helper resolves to that path
/// instead of using `build_example_rmw`. `case` is the directory
/// name under `examples/zephyr/rust/` (talker, listener, …).
fn zephyr_build_root() -> PathBuf {
    // issue 1596 — ONE derivation, `crate::zephyr::zephyr_build_root`. This
    // used to restate the WORKSPACE ladder (in-tree, then the legacy sibling)
    // and put images wherever the workspace was, i.e. in the tree every
    // worktree shares; once phase-440 W4 promoted the store it also looked in a
    // place the build no longer wrote.
    crate::zephyr::zephyr_build_root()
}

// issue 1016 — ~~`build_zephyr_rust_example_rmw`~~ stood here and named
// `build-rs-<case>-<rmw>`. That is the `rs` LANG TAG issue 0539 retired from
// both producers when the build side stopped spelling it: the west lane writes
// `build-rust-<case>-<rmw>` and `fixtures-manifest.py west-leaves` models only
// that. So this resolver could only ever name a build dir no lane builds — and
// `require_west_leaf_in_lane` fails OPEN on a name it cannot find, so no lane
// could skip it either. It had no callers; it was
// `get_prebuilt_zephyr_example("zephyr-rs-<case>", …)` spelt a second, wrong
// way. `check-west-leaf-vocabulary.py` now refuses the class.

/// phase-337 W2.f — the Zephyr Cortex-M witness (`mps2_an385`) leaf resolver.
///
/// Two things differ from every sibling above, and both are the point of the
/// board rather than incidental:
///
/// * `zephyr.elf`, not `zephyr.exe`. native_sim builds a HOST executable the
///   harness runs directly; this is a real image QEMU loads with `-kernel`.
/// * the build name carries a `cortex-m` segment, because the same
///   `(lang, role, rmw)` coordinate already names a native_sim leaf — the board
///   is the thing that distinguishes them, and it has to appear in the path or
///   the two builds collide in one directory.
///
/// `lang` is `"rust"`, `"c"` or `"cpp"`. This used to say "there is no rust arm:
/// issue 0432 blocks the `zephyr` crate on any board with gpio nodes" — **0432
/// was RESOLVED 2026-08-12 by phase-346 W2/W3**, the west lane has built
/// `build-cortex-m-rust-talker-zenoh` since, and
/// `zephyr_cortex_m_rust_zenoh_pubsub_e2e` calls this function with `"rust"`.
/// The sentence outlived its fact by four weeks and was still being read as a
/// constraint in phase-441 (corrected there, W1).
pub fn build_zephyr_cortex_m_example(lang: &str, case: &str, rmw: Rmw) -> TestResult<PathBuf> {
    build_zephyr_cortex_m_leaf(
        &format!("examples/zephyr/{lang}/{case}"),
        &format!("build-cortex-m-{lang}-{case}-{}", rmw.cmake_value()),
        lang,
        rmw,
    )
}

/// [`build_zephyr_cortex_m_example`] for a leaf that is not
/// `examples/zephyr/<lang>/<case>` — phase-482 W3's port templates, whose
/// Zephyr build glue sits beside the ported source it shares with the other
/// platforms. `leaf` is repo-relative; `build_name` is the row's
/// `west_build_name`, which is the directory the west lane writes.
pub fn build_zephyr_cortex_m_leaf(
    leaf: &str,
    build_name: &str,
    lang: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    let example_dir = project_root().join(leaf);
    if !example_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Example directory not found: {}",
            example_dir.display()
        )));
    }
    let binary_path = zephyr_build_root().join(format!("{build_name}/zephyr/zephyr.elf"));
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: leaf,
            lang: Some(lang),
            rmw: Some(rmw.cmake_value()),
            conf_files: None,
        },
    )
}

/// The overlay `[image.mps2_boot_report]` merges after the talker's zenoh
/// fragment — relative to the talker WORKSPACE root, so the staleness probe
/// watches the same file the build reads (issue 1036). It lives outside the
/// workspace (it is the test's), which is why it is named at all: everything
/// under the workspace is watched already.
pub const ZEPHYR_BOOT_REPORT_CONF: &str =
    "../../../../packages/testing/nros-tests/fixtures/zephyr-boot-report/arena-exhausted.conf";

/// Issue 1036 — the console-less `examples/zephyr/c/talker` image for
/// `mps2_an385` whose executor arena is too small for its first entity: the
/// (ZephyrQemuCortexM, C, BootReport) cell. Its only witness is the boot
/// report in RAM, so the test dumps memory rather than reading a console.
pub fn build_zephyr_cortex_m_c_boot_report() -> TestResult<PathBuf> {
    let leaf = "examples/zephyr/c/talker";
    let binary_path =
        zephyr_build_root().join("build-cortex-m-c-boot-report-zenoh/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: leaf,
            lang: Some("c"),
            rmw: Some(Rmw::Zenoh.cmake_value()),
            conf_files: Some(ZEPHYR_BOOT_REPORT_CONF),
        },
    )
}

/// phase-524 W4c -- the `examples/zephyr/c/talker` serial image for the
/// Nucleo-F767ZI (`[image.nucleo_serial]`), the
/// (ZephyrNucleoF767zi, C, Zenoh, Pubsub) cell's fixture. The board package
/// supplies its serial Kconfig, so the row's conf list is the leaf's own
/// `prj.conf`; the zenoh link is USART3, which the Renode twin puts on a host
/// pty (`crate::renode`).
pub fn build_zephyr_nucleo_c_serial_talker() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-nucleo-f767zi-c-talker-serial/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/zephyr/c/talker", "c"),
    )
}

/// #6499 -- the FVP board-import smoke image (`fixtures/board_import_fvp`), a
/// west row since #6499. Before, `tests/fvp_smoke.rs` resolved it by EXISTENCE
/// only, so an image built before a break booted and passed. Consumed by
/// `tests/fvp_smoke.rs`.
pub fn build_fvp_board_import() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-fvp-board-import/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: "packages/testing/nros-tests/fixtures/board_import_fvp",
            lang: Some("c"),
            rmw: Some("cyclonedds"),
            conf_files: Some("prj.conf"),
        },
    )
}

/// #6499 -- realtime-cpp's two-sched-task entry on the FVP
/// (`demo_bringup:fvp`), the Gated (Fvp, Cpp, Cyclonedds, RealtimeSchedTasks)
/// cell's image. Consumed by `tests/fvp_runtime_ws.rs`.
pub fn build_fvp_ws_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-fvp-ws-entry/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: "examples/workspaces/realtime-cpp",
            lang: Some("cpp"),
            rmw: Some("cyclonedds"),
            conf_files: None,
        },
    )
}

/// Issue 2389 -- the `examples/zephyr/rust/talker` native_sim image with a
/// 3 s connect budget (`[image.zephyr_connect_budget]`), the
/// (ZephyrNativeSim, Rust, Zenoh, ConnectBudget) cell's fixture. The test
/// passes its own locator at run time, so the row's baked one is never dialled.
pub fn build_zephyr_rust_connect_budget() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-rust-talker-connect-budget-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/zephyr/rust/talker", "rust"),
    )
}

/// Issue 2078 -- the files outside the talker workspace that
/// `[image.mps2_serial]` merges: the board package's Kconfig and the serial
/// delta after it. Relative to the workspace root; everything inside it is
/// watched already.
pub const ZEPHYR_CORTEX_M_SERIAL_CONF: &str = "../../../../packages/boards/nros-board-mps2-an385-zephyr/prj.conf;\
     ../../../../cmake/zephyr/mps2-an385-serial.conf";

/// Issue 2078 -- the `examples/zephyr/rust/talker` image for `mps2_an385` with
/// NO IP stack (zenoh over a UART). A link witness: the test reads its ELF.
pub fn build_zephyr_cortex_m_rust_serial_talker() -> TestResult<PathBuf> {
    let leaf = "examples/zephyr/rust/talker";
    let binary_path =
        zephyr_build_root().join("build-cortex-m-rust-talker-serial-zenoh/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: leaf,
            lang: Some("rust"),
            rmw: Some(Rmw::Zenoh.cmake_value()),
            conf_files: Some(ZEPHYR_CORTEX_M_SERIAL_CONF),
        },
    )
}

/// phase-521 W7 (RFC-0113 D2) -- the `build-cortex-m-c-idle-wake-<rmw>` rows:
/// the idle-wake witness for `mps2_an385`, one image per RMW (zenoh, xrce). It
/// prints its executor thread's switch-ins over five 1 s timer periods.
pub fn build_zephyr_cortex_m_idle_wake(rmw: Rmw) -> TestResult<PathBuf> {
    build_zephyr_cortex_m_leaf(
        "packages/testing/nros-tests/bins/idle-wake-zephyr-mps2",
        &format!("build-cortex-m-c-idle-wake-{}", rmw.cmake_value()),
        "c",
        rmw,
    )
}

/// Issue 2084 -- the `build-cortex-m-c-sched-task-stacks-dtcm-zenoh` row: one level
/// on the shim's sched task pool, `CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM` on, for an
/// `mps2_an385` given a "DTCM" region by the fixture's `app.overlay`. A link
/// witness: the test reads its ELF.
pub fn build_zephyr_cortex_m_sched_task_stacks_dtcm() -> TestResult<PathBuf> {
    let leaf = "packages/testing/nros-tests/bins/sched-task-stacks-dtcm-zephyr-mps2";
    let binary_path =
        zephyr_build_root().join("build-cortex-m-c-sched-task-stacks-dtcm-zenoh/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: leaf,
            lang: Some("c"),
            rmw: Some(Rmw::Zenoh.cmake_value()),
            conf_files: Some("prj.conf"),
        },
    )
}

/// Phase 168.4 — collapsed-shape Zephyr C / C++ example resolver.
/// `lang` is `"c"` or `"cpp"`. Mirrors the Rust resolver.
pub fn build_zephyr_cmake_example_rmw(lang: &str, case: &str, rmw: Rmw) -> TestResult<PathBuf> {
    let root = project_root();
    let example_dir = root.join(format!("examples/zephyr/{}/{}", lang, case));
    if !example_dir.exists() {
        return Err(TestError::BuildFailed(format!(
            "Example directory not found: {}",
            example_dir.display()
        )));
    }
    let binary_path = zephyr_build_root().join(format!(
        "build-{}-{}-{}/zephyr/zephyr.exe",
        lang,
        case,
        rmw.cmake_value()
    ));
    let leaf = format!("examples/zephyr/{lang}/{case}");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: &leaf,
            lang: Some(lang),
            rmw: Some(rmw.cmake_value()),
            conf_files: None,
        },
    )
}

/// phase-263 C2d — the Zephyr (native_sim) C WORKSPACE embedded entry (talker + listener),
/// built by the west lane (`zephyr-fixture-leaves.sh --include-workspace-entry`) into
/// `<zephyr-build-root>/build-ws-c-entry-zenoh/zephyr/zephyr.exe`. The C/C++ sibling of the
/// Rust workspace zephyr entry; consumed by `tests/entry_e2e.rs` (zephyr_c cell).
pub fn build_zephyr_workspace_c_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-c-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // phase-470 W5.b3 (issue 1288) — the WHOLE workspace, not
        // `src/zephyr_entry`: that package is deleted and the application is
        // generated under `build/`, so the watched tree is the one the image is
        // actually built from. Same shape as the Rust workspace entry
        // (`zephyr.rs`'s `ZEPHYR_WORKSPACE_ENTRY_SRC_KEY`), and it does not
        // under-watch — the entry pulls in sibling node packages either way.
        ZephyrLeafSource::zenoh("examples/workspaces/c", "c"),
    )
}

/// phase-263 C2c — the Zephyr (native_sim) C++ WORKSPACE embedded entry (the tutorial talker +
/// listener, typed `std_msgs::msg::String` since phase-535), built by the west lane into
/// `<zephyr-build-root>/build-ws-cpp-entry-zenoh/zephyr/zephyr.exe`. Consumed by
/// `tests/entry_e2e.rs` (zephyr_cpp cell).
pub fn build_zephyr_workspace_cpp_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-cpp-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // phase-470 W5.b3 (issue 1288) — the WHOLE workspace; see the C entry above.
        ZephyrLeafSource::zenoh("examples/workspaces/cpp", "cpp"),
    )
}

/// phase-263 C2c-zephyr — the Zephyr (native_sim) MIXED WORKSPACE embedded entry (C talker +
/// C++ listener + Rust heartbeat), built by the west lane into
/// `<zephyr-build-root>/build-ws-mixed-entry-zenoh/zephyr/zephyr.exe`. The Rust node is bundled
/// into the `nros_ws_runtime` umbrella staticlib (single Rust runtime). Consumed by
/// `tests/entry_e2e.rs` (zephyr_mixed cell).
pub fn build_zephyr_workspace_mixed_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-mixed-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The mixed entry links C, C++ AND Rust nodes, so `lang: None` —
        // no language API crate may be dropped from the watch set.
        ZephyrLeafSource {
            dir: "examples/workspaces/mixed",
            lang: None,
            rmw: Some("zenoh"),
            conf_files: None,
        },
    )
}

/// phase-276 W1 (#128) — the Zephyr (native_sim) PARAMETERISED Rust workspace Entry
/// (`features`'s `[image.zephyr_rust_params]`, a GENERATED west application since
/// phase-470 W5.b1): the param_talker node + the six ROS 2 parameter
/// services (the #128 fix made the `Framework::Zephyr` macro arm emit that registration).
/// Built by the west lane into `<zephyr-build-root>/build-ws-rs-params-entry-zenoh/zephyr/
/// zephyr.exe`; consumed by `tests/entry_e2e.rs` (zephyr_rust_params cell).
pub fn build_zephyr_workspace_rust_params_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-rs-params-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // phase-470 W5.b1 (issue 1288) — the leaf is the WHOLE
        // `workspaces/features` tree, not `src/<id>_entry`: that package is
        // deleted and `nros build` generates the application under
        // `build/<coord>/`. Same correction `ZEPHYR_WORKSPACE_ENTRY_SRC_KEY`
        // already carried for `workspaces/rust`, and it does not widen the
        // watch set in practice — the entry pulls in sibling node packages from
        // this workspace, so watching only its own directory under-watched.
        ZephyrLeafSource::zenoh("examples/workspaces/features", "rust"),
    )
}

/// Issue 1681 — the Zephyr (native_sim) C++ PARAMETERISED workspace Entry
/// (`features`'s `[image.zephyr_cpp_params]`, a generated west application): the
/// C++ param talker with the six ROS 2 parameter services, which did not LINK
/// before the generated application set `NROS_FEATURES`. Built by the west
/// lane into `<zephyr-build-root>/build-ws-cpp-params-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/entry_e2e.rs` (zephyr cpp params cell).
pub fn build_zephyr_workspace_cpp_params_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-cpp-params-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE, not `src/<id>_entry` — see
        // `build_zephyr_workspace_rust_params_entry` above (phase-470 W5.b1).
        ZephyrLeafSource::zenoh("examples/workspaces/features", "cpp"),
    )
}

/// phase-276 W3 (#128) — the Zephyr (native_sim) MANAGED (lifecycle) Rust workspace Entry
/// (`features`'s `[image.zephyr_rust_lifecycle]`, a GENERATED west application since
/// phase-470 W5.b1): the talker node + the five REP-2002 lifecycle
/// services with boot autostart (the #128 `Framework::Zephyr` lifecycle emit, now `apply_lifecycle_node`).
/// Built by the west lane into `<zephyr-build-root>/build-ws-rs-lifecycle-entry-zenoh/
/// zephyr/zephyr.exe`; consumed by `tests/entry_e2e.rs` (zephyr_rust_lifecycle cell).
pub fn build_zephyr_workspace_rust_lifecycle_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-rs-lifecycle-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE, not `src/<id>_entry` — see
        // `build_zephyr_workspace_rust_params_entry` above (phase-470 W5.b1).
        ZephyrLeafSource::zenoh("examples/workspaces/features", "rust"),
    )
}

/// phase-276 W5 — the Zephyr (native_sim) QOS-OVERRIDE Rust workspace Entry
/// (`features`'s `[image.zephyr_rust_qos]`, a GENERATED west application since
/// phase-470 W5.b1): reliable_talker publishes `/qos_chatter` with a
/// non-default profile (reliable + transient_local) and qos_listener subscribes with the
/// byte-identical profile, republishing the matched receive count on `/qos_ok`. Built by
/// the west lane into `<zephyr-build-root>/build-ws-rs-qos-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/entry_e2e.rs` (zephyr_rust_qos cell).
pub fn build_zephyr_workspace_rust_qos_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-rs-qos-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE, not `src/<id>_entry` — see
        // `build_zephyr_workspace_rust_params_entry` above (phase-470 W5.b1).
        ZephyrLeafSource::zenoh("examples/workspaces/features", "rust"),
    )
}

/// phase-276 W4 — the Zephyr (native_sim) E2E-SAFETY (CRC) Rust workspace Entry
/// (`safety`'s `[image.zephyr_rust_safety]`): the system declares
/// `features = ["safety"]`, so the zenoh backend attaches the E2E CRC + sequence
/// number on publish and validates on receive; safe_listener republishes its
/// CRC-VALIDATED count on `/safe_ok`. Built by the west lane into
/// `<zephyr-build-root>/build-ws-rs-safety-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/entry_e2e.rs` (zephyr_rust_safety cell).
///
/// phase-470 W5.b2 (issue 1288) — the leaf source is the WORKSPACE, because the
/// west application is GENERATED under `build/<coord>/` and
/// `src/zephyr_rust_safety_entry` no longer exists. Same move W5.a made for
/// `workspaces/rust`, and it never under-watches: the entry pulls in sibling node
/// packages and the bringup's Kconfig from that same tree.
pub fn build_zephyr_workspace_rust_safety_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-rs-safety-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/safety", "rust"),
    )
}

/// RFC-0071 D16 step 3 (issue 2372) — the `out-of-tree-rmw` fixture's image
/// on `board = "zephyr"` (native_sim): the talker on the workspace-provided
/// RMW backend `acme`, its west application generated by `nros build` and
/// built by the west lane (row `workspace-zephyr-out-of-tree-rmw`) into
/// `<zephyr-build-root>/build-ws-rs-out-of-tree-rmw-entry/zephyr/zephyr.exe`.
/// Consumed by `tests/out_of_tree_rmw_zephyr_e2e.rs`.
pub fn build_zephyr_out_of_tree_rmw_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-rs-out-of-tree-rmw-entry/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE: the application is generated under its `build/`, and
        // the backend it links is the workspace's own `src/acme_rmw`.
        ZephyrLeafSource::zenoh(
            "packages/testing/nros-tests/fixtures/out-of-tree-rmw",
            "rust",
        ),
    )
}

/// phase-276 W6 — the Zephyr (native_sim) MULTIHOST robot1 (talker) Rust workspace
/// Entry (`workspaces/rust`'s `[image.zephyr_robot1]`): `nros::main!(model =
/// "demo_bringup:config/multihost_robot1_model.yaml")` bakes only the robot1
/// slice of the multi-host launch — the talker (the per-host model is resolved
/// with `host:=robot1`; phase-326 / issue 0364). Paired with the NATIVE robot2
/// (listener) per-host entry so `/chatter` crosses hosts. Built by the west lane
/// into `<zephyr-build-root>/build-ws-rs-mh-robot1-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/multihost_e2e.rs` (zephyr_rust cell).
///
/// phase-477 W1 (issue 1288) — the leaf source is the WORKSPACE: the west
/// application is GENERATED under `build/<coord>/` and
/// `src/zephyr_entry_robot1` no longer exists. Same move as the safety sibling.
pub fn build_zephyr_workspace_rust_multihost_robot1_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-rs-mh-robot1-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/rust", "rust"),
    )
}

/// phase-276 W2 / issue 0128 half 2 — the Zephyr (native_sim) RT-SCHED-TASKS Rust
/// workspace Entry (`realtime-rust`'s `[image.zephyr]`): `system.toml`
/// declares two `[tasks.*]` with `[tasks.*.zephyr]` priorities, so the macro
/// emits `ZephyrBoard::run_sched_tasks` — one k_thread per sched task over ONE shared
/// session; ctrl (10 ms, high) publishes `/ctrl`, telem (100 ms, low)
/// publishes `/telem`. Built by the west lane into
/// `<zephyr-build-root>/build-ws-rs-realtime-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/realtime_sched_tasks_zephyr_entry_e2e.rs`.
///
/// phase-470 W5.b2 (issue 1288) — the leaf source is the WORKSPACE, for the
/// reason the safety sibling above gives. This is also the image whose board
/// features are DERIVED from the `[tasks.*]` block named here
/// (`builder::entry::schedule_board_features`), so that block is a build input
/// and watching the whole workspace is what keeps it one.
pub fn build_zephyr_workspace_rust_realtime_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-rs-realtime-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-rust", "rust"),
    )
}

/// GitHub #6753 -- `realtime-rust`'s `[image.zephyr_a53]`: the Rust level image
/// on `qemu_cortex_a53/smp`, a 64-bit target whose level threads run on the
/// shim's pool slot. Consumed by `tests/realtime_sched_tasks_e2e.rs`.
pub fn build_zephyr_workspace_rust_realtime_entry_a53() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-rs-realtime-entry-a53/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-rust", "rust"),
    )
}

/// GitHub #6785 -- `realtime-rust`'s `[image.zephyr_a53_debug]`: the a53 image
/// built from the native_sim image's configuration (connection manager, net
/// shell, CONFIG_DEBUG). Consumed by `tests/realtime_sched_tasks_e2e.rs`.
pub fn build_zephyr_workspace_rust_realtime_entry_a53_debug() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-rs-realtime-entry-a53-debug/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-rust", "rust"),
    )
}

/// GitHub #6753 -- `realtime-rust`'s `[image.zephyr_mps2]`: the same image on
/// `mps2/an385`, the 32-bit sibling. Consumed by
/// `tests/realtime_sched_tasks_e2e.rs`.
pub fn build_zephyr_workspace_rust_realtime_entry_mps2() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-rs-realtime-entry-mps2/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-rust", "rust"),
    )
}

/// issue 1537 — the Zephyr (native_sim) DERIVED-sched-task Rust workspace Entry
/// (`realtime-rust`'s `derived_bringup`, `[image.zephyr_derived]`): no authored
/// `[tasks.*]`, a contract, and an image whose `env` NROS_ZENOH_READ_PRIORITY row moves the
/// zenoh read task's band, so `nros::main!` must allocate the derived sched tasks out
/// of THIS image's `.config` to land below its transport. Built by the west lane
/// into `<zephyr-build-root>/build-ws-rs-realtime-derived-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/sched_dims_applied_e2e.rs` (`DerivedSchedTaskBelowTransport`),
/// which also reads the `.config` beside the image.
///
/// The leaf source is the WORKSPACE for the reason the authored sibling above
/// gives: the bringup's contract and Kconfig are build inputs.
pub fn build_zephyr_workspace_rust_realtime_derived_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-rs-realtime-derived-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-rust", "rust"),
    )
}

/// phase-281 W3b — the Zephyr (native_sim) RT-SCHED-TASKS C++ workspace Entry
/// (`realtime-cpp/src/zephyr_entry`): the FIRST full west link + runtime proof of
/// the W3a `ZephyrBoard::run_sched_tasks` seam. `demo_bringup/system.toml` declares two
/// `[tasks.*]` with `[tasks.*.zephyr]` priorities, so the C++ codegen emits a plain
/// `int main(void)` calling `ZephyrBoard::run_sched_tasks` (`nros_board_zephyr_run_sched_tasks`) —
/// one k_thread per sched task over ONE shared session; ctrl (10 ms, high) publishes `/ctrl`,
/// telem (100 ms, low) publishes `/telem`. Built by the west lane into
/// `<zephyr-build-root>/build-ws-cpp-realtime-entry-zenoh/zephyr/zephyr.exe`; consumed by
/// `tests/realtime_sched_tasks_cpp_zephyr_e2e.rs`.
pub fn build_zephyr_workspace_cpp_realtime_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-cpp-realtime-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // phase-470 W5.b3 (issue 1288) — the WHOLE workspace; see the C entry above.
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-cpp", "cpp"),
    )
}

/// issue 1575 — the Zephyr (native_sim) DERIVED-sched-task C++ workspace Entry
/// (`derived-sched-tasks-cpp/src/zephyr_entry`): four components with no authored
/// `[tasks.*]`, so `codegen entry` derives one sched task per node from the contract
/// in the synced SystemModel. The image issue 1551 exhausted the platform heap
/// on. Built by the west lane into
/// `<zephyr-build-root>/build-ws-cpp-derived-sched-tasks-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/realtime_sched_tasks_e2e.rs` (`zephyr/cpp-derived`).
pub fn build_zephyr_workspace_cpp_derived_sched_tasks_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-cpp-derived-sched-tasks-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE, not `src/zephyr_entry`, for the reason the Rust
        // derived sibling above gives: the sched task table is derived from the
        // bringup's contract, which lives outside the entry package.
        ZephyrLeafSource::zenoh("examples/workspaces/derived-sched-tasks-cpp", "cpp"),
    )
}

/// phase-509 P9 -- the Zephyr (native_sim) THREE-LEVEL C++ workspace Entry
/// (`examples/workspaces/levels-cpp`): three components at three contract
/// rates, so the derivation gives three preemption levels and the runner
/// spawns one worker per level. Built by the west lane into
/// `<zephyr-build-root>/build-ws-cpp-levels-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/realtime_sched_tasks_e2e.rs` (`zephyr/cpp-levels`).
pub fn build_zephyr_workspace_cpp_levels_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-cpp-levels-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE: the levels are derived from the bringup's contract.
        ZephyrLeafSource::zenoh("examples/workspaces/levels-cpp", "cpp"),
    )
}

/// phase-474 T4 -- the Zephyr (native_sim) violation-channel fixture
/// (`examples/workspaces/violation-cpp`): one C++ handler whose contracted
/// 10 Hz timer path overruns once after it arms the monitors. Built by the
/// west lane into
/// `<zephyr-build-root>/build-ws-cpp-violation-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/violation_channel_e2e.rs`.
pub fn build_zephyr_workspace_cpp_violation_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-ws-cpp-violation-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        // The WORKSPACE: the monitor row is derived from the bringup's
        // contract, which lives outside the entry package.
        ZephyrLeafSource::zenoh("examples/workspaces/violation-cpp", "cpp"),
    )
}

/// phase-544 W2 (issue 2273) -- the same violation-channel workspace on the
/// Zephyr Cortex-M QEMU board (`demo_bringup:zephyr_mps2`, board
/// `mps2-an385-zephyr`): the arming and the latency measurement on an emulated
/// core's own timer. `zephyr.elf`, not `zephyr.exe`: a real Cortex-M3 image.
/// Built by the west lane into
/// `<zephyr-build-root>/build-cortex-m-ws-cpp-violation-entry-zenoh/zephyr/zephyr.elf`
/// (row `workspace-zephyr-cortex-m-cpp-violation`); consumed by
/// `tests/violation_channel_e2e.rs`.
pub fn build_zephyr_cortex_m_workspace_cpp_violation_entry() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-cortex-m-ws-cpp-violation-entry-zenoh/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/violation-cpp", "cpp"),
    )
}

/// Issue 2780's lifecycle term -- two managed C nodes on XRCE on
/// the Zephyr Cortex-M QEMU board (`features`' `demo_bringup:
/// zephyr_mps2_c_lifecycle_pair_xrce`, board `mps2-an385-zephyr`). The image
/// states no heap, so it boots on the floor the configure derives from its two
/// lifecycle machines. `zephyr.elf`, a real Cortex-M3 image. Built by the west
/// lane into
/// `<zephyr-build-root>/build-cortex-m-ws-c-lifecycle-pair-xrce/zephyr/zephyr.elf`
/// (row `workspace-zephyr-cortex-m-c-lifecycle-pair-xrce`); consumed by
/// `tests/zephyr_cortex_m_qemu.rs`.
pub fn build_zephyr_cortex_m_workspace_c_lifecycle_pair_xrce() -> TestResult<PathBuf> {
    let binary_path =
        zephyr_build_root().join("build-cortex-m-ws-c-lifecycle-pair-xrce/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource {
            dir: "examples/workspaces/features",
            lang: Some("c"),
            rmw: Some(Rmw::Xrce.cmake_value()),
            conf_files: None,
        },
    )
}

/// phase-281 W3c — the Zephyr (native_sim) RT-SCHED-TASKS C workspace Entry
/// (`realtime-c`'s `demo_bringup:zephyr`, generated since phase-477 W1): the FIRST full west link + runtime proof of the
/// W3a `ZephyrBoard::run_sched_tasks` seam for a C node (closes the c×zephyr cell).
/// `demo_bringup/system.toml` declares two `[tasks.*]` with `[tasks.*.zephyr]` priorities,
/// so the C codegen emits a plain `int main(void)` calling `ZephyrBoard::run_sched_tasks`
/// (`nros_board_zephyr_run_sched_tasks`) — one k_thread per sched task over ONE shared session; ctrl
/// (10 ms, high) publishes `/ctrl`, telem (100 ms, low) publishes `/telem`. Built by the
/// west lane into `<zephyr-build-root>/build-ws-c-realtime-entry-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/realtime_sched_tasks_c_zephyr_e2e.rs`.
pub fn build_zephyr_workspace_c_realtime_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-c-realtime-entry-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-c", "c"),
    )
}

/// Issue 2766 — the `workspace-zephyr-c-realtime-ctf` row: the realtime-c
/// sched-task image with Zephyr CTF tracing and callback tracing on
/// (`demo_bringup:zephyr_ctf`). Built by the west lane into
/// `<zephyr-build-root>/build-ws-c-realtime-ctf-zenoh/zephyr/zephyr.exe`;
/// consumed by `tests/zephyr_ctf_markers.rs`.
pub fn build_zephyr_workspace_c_realtime_ctf_entry() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-c-realtime-ctf-zenoh/zephyr/zephyr.exe");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-c", "c"),
    )
}

/// issue 0260 / phase-356 W3 — the SMP realtime entry.
///
/// `zephyr.elf`, not `zephyr.exe`: this is a real aarch64 image for
/// `qemu_cortex_a53/.../smp`, the tree's only multi-core Zephyr target, where a
/// `core` dim can be verified as PLACEMENT rather than only as acceptance.
/// Same workspace as the native_sim C row, a different bringup: `smp_bringup`
/// (`core = 1`) declares `[image.zephyr_smp]`. Both applications are generated
/// (phase-477 W1), so the leaf source is the WORKSPACE, as for every other
/// generated entry.
pub fn build_zephyr_workspace_c_realtime_entry_smp() -> TestResult<PathBuf> {
    let binary_path = zephyr_build_root().join("build-ws-c-realtime-entry-smp/zephyr/zephyr.elf");
    require_prebuilt_binary_fresh_zephyr(
        &binary_path,
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-c", "c"),
    )
}

/// Issue 2897 — the SMP realtime entry with SNTP re-sync
/// (`[image.zephyr_smp_sntp_resync]`), built so the stack-floor walk covers a
/// 64-bit Arm image's main thread and its re-sync thread. Returns the build's
/// stack-floor `report.json`, after checking the image it describes is fresh.
pub fn build_zephyr_workspace_c_realtime_smp_sntp_resync_report() -> TestResult<PathBuf> {
    let dir = zephyr_build_root().join("build-ws-c-realtime-entry-smp-sntp-resync");
    require_prebuilt_binary_fresh_zephyr(
        &dir.join("zephyr/zephyr.elf"),
        ZephyrLeafSource::zenoh("examples/workspaces/realtime-c", "c"),
    )?;
    Ok(dir.join("nros/stack-floor/report.json"))
}

/// Phase 118.C — collapsed-shape ThreadX-RV64 C / C++ example resolver.
pub fn build_threadx_rv64_cmake_example_rmw(
    lang: &str,
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    build_example_cmake_rmw(
        &format!("rv-virt-threadx/{}/{}", lang, case),
        binary_name,
        rmw,
    )
}

/// Phase 118.B.5 — collapsed-shape NuttX C / C++ example resolver.
pub fn build_nuttx_cmake_example_rmw(
    lang: &str,
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    build_example_cmake_rmw(
        &format!("qemu-armv7a-nuttx/{}/{}", lang, case),
        binary_name,
        rmw,
    )
}

/// Phase 118.D — collapsed-shape FreeRTOS C / C++ example resolver.
/// `lang` is `"c"` or `"cpp"`. Binary lands at
/// `examples/mps2-an385-freertos/<lang>/<case>/build-<rmw>/<binary>`.
pub fn build_freertos_cmake_example_rmw(
    lang: &str,
    case: &str,
    binary_name: &str,
    rmw: Rmw,
) -> TestResult<PathBuf> {
    build_example_cmake_rmw(
        &format!("mps2-an385-freertos/{}/{}", lang, case),
        binary_name,
        rmw,
    )
}

/// Build native-rs-listener (cached)
pub fn build_native_listener() -> TestResult<&'static Path> {
    NATIVE_LISTENER_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "listener", Rmw::Zenoh))
        .map(|p| p.as_path())
}

static NATIVE_RS_LOGGING_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// #102 H3 — the `linux/rust/logging` example (cached). Distinct from the
/// `logging-smoke-*` bins: after firing every severity once it RAISES the runtime
/// threshold to `Warn` and fires them again, so the consuming e2e can assert the
/// runtime level filter (round-2 trace/debug/info suppressed) that the smoke bins
/// never exercise.
pub fn build_native_logging() -> TestResult<&'static Path> {
    NATIVE_RS_LOGGING_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/logging"))
        .map(|p| p.as_path())
}

/// One of the linux Rust demos whose hand-written `main` is its workspace
/// image's OWNED entry (RFC-0071 D19, phase-535 W6): its `linux` image, the
/// binary named after the entry package.
fn linux_rust_owned_entry(dir: &str) -> TestResult<PathBuf> {
    migrated_leaf_binary(
        dir,
        Rmw::Zenoh,
        crate::fixtures::migrated_leaf::LeafVariant::Image("linux"),
    )
    .unwrap_or_else(|| Err(not_migrated(dir)))
}

/// Phase 115.F — the custom-transport talker example (cached).
pub fn build_native_custom_transport_talker() -> TestResult<&'static Path> {
    NATIVE_CT_TALKER_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/custom-transport-talker"))
        .map(|p| p.as_path())
}

/// Phase 211.I — resolve the prebuilt mixed-RMW bridge fixture binary
/// (`packages/testing/nros-tests/bins/bridge-zenoh-to-xrce-fwd`). Used by
/// `tests/bridge_mixed_rmw.rs` to forward zenoh `/chatter` samples into an
/// XRCE-DDS session: two RMW sessions in one process, one zenoh-side callback
/// republishing directly onto the XRCE egress, with no time-triggered window
/// gating. Its type constants are documented in the bin's own `main.rs`.
///
/// The fixture sits in its own Cargo workspace (`[workspace]` table); the
/// test fails (`unmet!`) when the binary is missing.
pub fn build_bridge_zenoh_to_xrce_fwd() -> TestResult<&'static Path> {
    NATIVE_BRIDGE_ZENOH_XRCE_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/bridge-zenoh-to-xrce-fwd",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/bridge-zenoh-to-xrce-fwd"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Issue 0053 — resolve the prebuilt `bridge-zenoh-to-cyclonedds-fwd` fixture
/// (`packages/testing/nros-tests/bins/bridge-zenoh-to-cyclonedds-fwd`). Used by
/// `tests/bridge_zenoh_to_cyclonedds.rs` to forward zenoh `/chatter` samples onto
/// a Cyclone DDS egress session. The stock-cyclonedds sibling of
/// [`build_bridge_zenoh_to_xrce_fwd`]; links the vendored CycloneDDS and stages
/// the `std_msgs/String` descriptor before raw publish. Its own Cargo workspace;
/// the test fails (`unmet!`) when the binary is missing.
pub fn build_bridge_zenoh_to_cyclonedds_fwd() -> TestResult<&'static Path> {
    NATIVE_BRIDGE_ZENOH_CYCLONEDDS_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/bridge-zenoh-to-cyclonedds-fwd",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/bridge-zenoh-to-cyclonedds-fwd"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Phase 211.H — resolve the prebuilt `qos-override-pubsub` fixture binary
/// (`packages/testing/nros-tests/bins/qos-override-pubsub`). Used by
/// `tests/qos_overrides_runtime_delivery.rs` to prove a per-topic QoS override
/// is honoured on a live entity + still delivers cross-process. Its own Cargo
/// workspace; the test fails (`unmet!`) when the binary is missing.
pub fn build_qos_override_pubsub() -> TestResult<&'static Path> {
    NATIVE_QOS_OVERRIDE_PUBSUB_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/qos-override-pubsub",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/qos-override-pubsub"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Phase 250 Wave 5 — resolve the prebuilt `declarative-safety-listener` fixture
/// (`packages/testing/nros-tests/bins/declarative-safety-listener`). A
/// declarative (`Node` + `.safety()`) subscriber that surfaces `ctx.integrity()`;
/// paired with the safety talker in `tests/safety_e2e.rs`. Own Cargo workspace;
/// the test fails (`unmet!`) when the binary is missing.
pub fn build_native_declarative_safety_listener() -> TestResult<&'static Path> {
    NATIVE_DECLARATIVE_SAFETY_LISTENER_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/declarative-safety-listener",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/declarative-safety-listener"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// phase-467 Q4 — resolve the prebuilt `rosout-talker` fixture binary
/// (`packages/testing/nros-tests/bins/rosout-talker`), ledger row
/// `c:logging_rosout_enabled`. Logs through `nros_log` and pumps
/// `nros_node::rosout` onto `/rosout`; paired with a stock
/// `ros2 topic echo /rosout` in `tests/rosout_interop.rs`. Own Cargo
/// workspace; the test fails (`unmet!`) when the binary is missing.
pub fn build_rosout_talker() -> TestResult<&'static Path> {
    NATIVE_ROSOUT_TALKER_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — a one-package workspace whose image builds the
            // OWNED entry (RFC-0071 D19).
            let dir = "packages/testing/nros-tests/bins/rosout-talker";
            migrated_leaf_binary(
                dir,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// phase-479 W5 (RFC-0102 D5) — resolve the prebuilt `log-arena-probe`
/// fixture binary (`packages/testing/nros-tests/bins/log-arena-probe`). Built
/// for the `native` board (which states `[knobs.log] dynamic_loggers`)
/// with an `[image.linux] env` that states `NROS_LOG_DYNAMIC_LOGGERS`, so the
/// capacity it reports says which rung won. Consumed by
/// `tests/log_arena_knob.rs`. A one-package workspace since phase-531 W7: the
/// program's own `main` is the `linux` image's owned entry (RFC-0071 D19).
pub fn build_log_arena_probe() -> TestResult<&'static Path> {
    NATIVE_LOG_ARENA_PROBE_BINARY
        .get_or_try_init(|| {
            linux_rust_owned_entry("packages/testing/nros-tests/bins/log-arena-probe")
        })
        .map(|p| p.as_path())
}

/// Phase 211 acceptance — resolve the prebuilt `ros2-string-interop` fixture
/// binary (`packages/testing/nros-tests/bins/ros2-string-interop`). A nano-ros
/// raw `std_msgs/String` subscriber on `/chatter`, paired with a stock
/// `demo_nodes_cpp talker` in `tests/demo_nodes_cpp_interop.rs`. Own Cargo
/// workspace; the test fails (`unmet!`) when the binary is missing.
pub fn build_ros2_string_interop() -> TestResult<&'static Path> {
    NATIVE_ROS2_STRING_INTEROP_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/ros2-string-interop",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/ros2-string-interop"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Phase 115.F — the custom-transport listener example (cached).
pub fn build_native_custom_transport_listener() -> TestResult<&'static Path> {
    NATIVE_CT_LISTENER_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/custom-transport-listener"))
        .map(|p| p.as_path())
}

/// The linux Rust lifecycle node (cached). Its bringup declares the
/// `lifecycle` service family, so the `ros2 lifecycle *` service surface is
/// exposed for interop tests.
pub fn build_native_lifecycle_node() -> TestResult<&'static Path> {
    NATIVE_LIFECYCLE_NODE_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/lifecycle-node"))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the qemu-test binary path
#[rstest::fixture]
pub fn qemu_binary() -> PathBuf {
    build_qemu_test().require("qemu-test").to_path_buf()
}

/// Cached path to the Phase 88.15.a `logging-smoke-mps2-baremetal`
/// fixture binary (bare-metal MPS2-AN385 nros-log smoke).
static LOGGING_SMOKE_MPS2_BAREMETAL_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt Phase 88.15.a logging smoke binary. The
/// fixture must already be built (`just qemu build-fixtures`).
pub fn build_logging_smoke_mps2_baremetal() -> TestResult<&'static Path> {
    LOGGING_SMOKE_MPS2_BAREMETAL_BINARY
        // Phase 226.D — built into build/cargo-fixtures/baremetal.
        .get_or_try_init(|| require_qemu_baremetal_fixture("logging-smoke-mps2-baremetal"))
        .map(|p| p.as_path())
}

/// Cached path to the Phase 88.15.b `logging-smoke-freertos-mps2`
/// fixture binary (MPS2-AN385 + FreeRTOS + lwIP nros-log smoke).
static LOGGING_SMOKE_FREERTOS_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt Phase 88.15.b logging smoke binary.
pub fn build_logging_smoke_freertos_mps2() -> TestResult<&'static Path> {
    LOGGING_SMOKE_FREERTOS_MPS2_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — an owned-entry workspace row (issue 2448).
            migrated_leaf_binary(
                LOGGING_SMOKE_FREERTOS_MPS2_DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Image("mps2-an385-freertos"),
            )
            .unwrap_or_else(|| Err(not_migrated(LOGGING_SMOKE_FREERTOS_MPS2_DIR)))
        })
        .map(|p| p.as_path())
}

/// The FreeRTOS MPS2 logging-smoke leaf; it builds two images.
const LOGGING_SMOKE_FREERTOS_MPS2_DIR: &str =
    "packages/testing/nros-tests/bins/logging-smoke-freertos-mps2";

/// The same logging program as [`build_logging_smoke_freertos_mps2`], built in
/// the compact log format (`[image.mps2-an385-freertos-compact]`, row
/// `freertos-logging-smoke-mps2-compact`): its console carries encoded
/// records, which the test decodes against this ELF.
pub fn build_logging_smoke_freertos_mps2_compact() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            migrated_leaf_binary(
                LOGGING_SMOKE_FREERTOS_MPS2_DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Image("mps2-an385-freertos-compact"),
            )
            .unwrap_or_else(|| Err(not_migrated(LOGGING_SMOKE_FREERTOS_MPS2_DIR)))
        })
        .map(|p| p.as_path())
}

/// The C logging image in the compact format
/// (`logging-smoke-freertos-c-mps2`, row `freertos-c-logging-smoke-mps2-compact`):
/// a C component's records, linked through CMake.
pub fn build_logging_smoke_freertos_c_mps2() -> TestResult<&'static Path> {
    static BINARY: OnceCell<PathBuf> = OnceCell::new();
    BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/logging-smoke-freertos-c-mps2";
            migrated_leaf_binary_named(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
                "logging_smoke",
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Issue 1906 — the condvar contract image for FreeRTOS + MPS2-AN385.
static CONDVAR_CONTRACT_FREERTOS_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

static ISR_WAKE_BAREMETAL_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Issue 2706 -- the prebuilt `isr-wake-baremetal-mps2` image: the bare-metal
/// twin of [`build_isr_wake_freertos_mps2`].
pub fn build_isr_wake_baremetal_mps2() -> TestResult<&'static Path> {
    ISR_WAKE_BAREMETAL_MPS2_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/isr-wake-baremetal-mps2";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

static ISR_WAKE_FREERTOS_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Issue 2696 -- the prebuilt `isr-wake-freertos-mps2` image: a timer
/// interrupt triggers a guard condition through `trigger_from_isr`.
pub fn build_isr_wake_freertos_mps2() -> TestResult<&'static Path> {
    ISR_WAKE_FREERTOS_MPS2_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/isr-wake-freertos-mps2";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

static ISR_WAKE_FREERTOS_C_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Phase 579 W1b -- the prebuilt `isr-wake-freertos-c-mps2` image: a C timer
/// interrupt handler signals a device completion through
/// `nros_completion_signal_from_isr`.
pub fn build_isr_wake_freertos_c_mps2() -> TestResult<&'static Path> {
    ISR_WAKE_FREERTOS_C_MPS2_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/isr-wake-freertos-c-mps2";
            migrated_leaf_binary_named(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
                "isr_wake",
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Issue 2428 -- one image of `lifecycle-freertos-mps2`: a managed talker in
/// `lang` (`"c"`, `"cpp"` or `"rust"`) on FreeRTOS QEMU, booting unconfigured.
pub fn build_lifecycle_freertos_mps2(lang: &str) -> TestResult<&'static Path> {
    static C: OnceCell<PathBuf> = OnceCell::new();
    static CPP: OnceCell<PathBuf> = OnceCell::new();
    static RUST: OnceCell<PathBuf> = OnceCell::new();
    let (cell, image, binary) = match lang {
        "c" => (&C, "freertos_c", "freertos_c_entry"),
        "cpp" => (&CPP, "freertos_cpp", "freertos_cpp_entry"),
        "rust" => (&RUST, "freertos_rust", "freertos_rust_entry"),
        other => {
            return Err(TestError::BuildFailed(format!(
                "no lifecycle-freertos-mps2 image for language `{other}`"
            )));
        }
    };
    cell.get_or_try_init(|| {
        const DIR: &str = "packages/testing/nros-tests/bins/lifecycle-freertos-mps2";
        migrated_leaf_binary_named(
            DIR,
            Rmw::Zenoh,
            crate::fixtures::migrated_leaf::LeafVariant::Image(image),
            binary,
        )
        .unwrap_or_else(|| Err(not_migrated(DIR)))
    })
    .map(|p| p.as_path())
}

/// Issue 2428 -- the native nano-ros lifecycle client that drives
/// `lifecycle-freertos-mps2` through its transitions.
pub fn build_lifecycle_driver() -> TestResult<&'static Path> {
    static BIN: OnceCell<PathBuf> = OnceCell::new();
    BIN.get_or_try_init(|| {
        const DIR: &str = "packages/testing/nros-tests/bins/lifecycle-driver";
        migrated_leaf_binary(
            DIR,
            Rmw::Zenoh,
            crate::fixtures::migrated_leaf::LeafVariant::Plain,
        )
        .unwrap_or_else(|| Err(not_migrated(DIR)))
    })
    .map(|p| p.as_path())
}

/// Resolve the prebuilt `condvar-contract-freertos-mps2` image. Built in the
/// `freertos rust` fixture lane at the `freertos-qemu` profile, like the
/// logging smoke beside it.
pub fn build_condvar_contract_freertos_mps2() -> TestResult<&'static Path> {
    CONDVAR_CONTRACT_FREERTOS_MPS2_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — an owned-entry workspace row (issue 2448).
            const DIR: &str = "packages/testing/nros-tests/bins/condvar-contract-freertos-mps2";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Issue 2507 — the task stack guard image for FreeRTOS + MPS2-AN385.
static STACK_GUARD_FREERTOS_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt `stack-guard-freertos-mps2` image, an owned-entry
/// workspace row like the condvar contract image beside it.
pub fn build_stack_guard_freertos_mps2() -> TestResult<&'static Path> {
    STACK_GUARD_FREERTOS_MPS2_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/stack-guard-freertos-mps2";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// phase-578 W2 — the fault report image for FreeRTOS + MPS2-AN385.
static FAULT_REPORT_FREERTOS_MPS2_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt `fault-report-freertos-mps2` image, an owned-entry
/// workspace row like the stack guard image beside it.
pub fn build_fault_report_freertos_mps2() -> TestResult<&'static Path> {
    FAULT_REPORT_FREERTOS_MPS2_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/fault-report-freertos-mps2";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Issue 1906 — the condvar contract image for ThreadX Linux.
static CONDVAR_CONTRACT_THREADX_LINUX_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt `condvar-contract-threadx-linux` image.
pub fn build_condvar_contract_threadx_linux() -> TestResult<&'static Path> {
    CONDVAR_CONTRACT_THREADX_LINUX_BINARY
        // phase-531 W7 — an owned-entry workspace row (issue 2448).
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/condvar-contract-threadx-linux";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-2745 `isr-wake-threadx-linux` image.
static ISR_WAKE_THREADX_LINUX_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt `isr-wake-threadx-linux` image: the hosted ThreadX
/// port's timer interrupt signals the wake a parked thread waits on.
pub fn build_isr_wake_threadx_linux() -> TestResult<&'static Path> {
    ISR_WAKE_THREADX_LINUX_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/isr-wake-threadx-linux";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-2706 `isr-wake-threadx-riscv64` image.
static ISR_WAKE_THREADX_RISCV64_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Issue 2706 -- the prebuilt `isr-wake-threadx-riscv64` image: the RISC-V
/// `virt` machine timer triggers a guard condition while the executor parks.
/// Workspace row `threadx-riscv64-isr-wake`, built in the threadx_riscv64
/// fixture lane like the logging smoke beside it.
pub fn build_isr_wake_threadx_riscv64() -> TestResult<&'static Path> {
    ISR_WAKE_THREADX_RISCV64_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/isr-wake-threadx-riscv64";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the Phase 88.15.d `logging-smoke-threadx-riscv64`
/// fixture binary (ThreadX + NetX Duo on QEMU `virt` RV64).
static LOGGING_SMOKE_THREADX_RISCV64_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt Phase 88.15.d logging smoke binary.
pub fn build_logging_smoke_threadx_riscv64() -> TestResult<&'static Path> {
    LOGGING_SMOKE_THREADX_RISCV64_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — an owned-entry workspace row (issue 2448).
            const DIR: &str = "packages/testing/nros-tests/bins/logging-smoke-threadx-riscv64";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-1706 `param-store-threadx-riscv64` fixture binary.
static PARAM_STORE_THREADX_RISCV64_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt issue-1706 rv-virt-threadx image that carves its
/// parameter store from the executor backing: workspace row
/// `threadx-riscv64-param-store`, the generated entry of the bringup's
/// `[image.rv-virt-threadx]` (phase-531 W7), built by
/// `just threadx_riscv64 build-fixture-extras`.
pub fn build_param_store_threadx_riscv64() -> TestResult<&'static Path> {
    PARAM_STORE_THREADX_RISCV64_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "threadx-riscv64-param-store",
                "riscv64gc-unknown-none-elf",
                "rv_virt_threadx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-2812 `param-five-node` fixture binary.
static PARAM_FIVE_NODE_THREADX_RISCV64_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt issue-2812 rv-virt-threadx image with FIVE
/// parameter-serving nodes: workspace row `threadx-riscv64-param-five-node`,
/// the generated entry of the bringup's `[image.rv-virt-threadx]`, built with
/// the other threadx-riscv64 workspace rows.
pub fn build_param_five_node_threadx_riscv64() -> TestResult<&'static Path> {
    PARAM_FIVE_NODE_THREADX_RISCV64_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "threadx-riscv64-param-five-node",
                "riscv64gc-unknown-none-elf",
                "rv_virt_threadx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-2812 `param-five-node` FreeRTOS image.
static PARAM_FIVE_NODE_FREERTOS_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt issue-2812 mps2-an385-freertos image with FIVE
/// parameter-serving nodes: workspace row `freertos-param-five-node`, the
/// generated entry of the bringup's `[image.mps2-an385-freertos]`.
pub fn build_param_five_node_freertos() -> TestResult<&'static Path> {
    PARAM_FIVE_NODE_FREERTOS_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "freertos-param-five-node",
                "thumbv7m-none-eabi",
                "mps2_an385_freertos_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-1706 `param-store-nuttx-qemu-arm` fixture binary.
static PARAM_STORE_NUTTX_QEMU_ARM_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt issue-1706 NuttX QEMU ARM image that carves its
/// parameter store from the executor backing: workspace row
/// `nuttx-param-store`, the generated entry of the bringup's
/// `[image.qemu-armv7a-nuttx]` (phase-531 W7), built by
/// `just nuttx build-fixtures-arm`.
pub fn build_param_store_nuttx_qemu_arm() -> TestResult<&'static Path> {
    PARAM_STORE_NUTTX_QEMU_ARM_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "nuttx-param-store",
                "armv7a-nuttx-eabihf",
                "qemu_armv7a_nuttx_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-0697 `pool-exhaustion-threadx-linux` fixture binary.
static POOL_EXHAUSTION_THREADX_LINUX_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt ThreadX Linux zenoh session-pool exhaustion binary.
///
/// issue 0697 — the arm this image executes was hardened for `no_std` targets by
/// issue 0589 and, until this fixture, had never run on one.
pub fn build_pool_exhaustion_threadx_linux() -> TestResult<&'static Path> {
    POOL_EXHAUSTION_THREADX_LINUX_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — an owned-entry workspace row (issue 2448).
            const DIR: &str = "packages/testing/nros-tests/bins/pool-exhaustion-threadx-linux";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the issue-2732 `sched-task-pool-refusal-threadx-linux` fixture binary.
static SCHED_TASK_POOL_REFUSAL_THREADX_LINUX_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt ThreadX Linux image that spawns a task whose stack no
/// sizing descriptor states, so the byte pool refuses it at boot (issue 2732).
pub fn build_sched_task_pool_refusal_threadx_linux() -> TestResult<&'static Path> {
    SCHED_TASK_POOL_REFUSAL_THREADX_LINUX_BINARY
        .get_or_try_init(|| {
            const DIR: &str =
                "packages/testing/nros-tests/bins/sched-task-pool-refusal-threadx-linux";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the `logging-smoke-threadx-linux` fixture binary.
static LOGGING_SMOKE_THREADX_LINUX_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt ThreadX Linux logging smoke binary.
pub fn build_logging_smoke_threadx_linux() -> TestResult<&'static Path> {
    LOGGING_SMOKE_THREADX_LINUX_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — an owned-entry workspace row (issue 2448).
            const DIR: &str = "packages/testing/nros-tests/bins/logging-smoke-threadx-linux";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Cached path to the Phase 88.15.c `logging-smoke-nuttx-qemu-arm`
/// fixture binary (NuttX flat-build kernel image for QEMU ARM virt).
static LOGGING_SMOKE_NUTTX_QEMU_ARM_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the issue-2706 `isr-wake-nuttx-qemu-arm` image.
static ISR_WAKE_NUTTX_QEMU_ARM_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Issue 2706 -- the prebuilt `isr-wake-nuttx-qemu-arm` image: a watchdog in
/// the timer interrupt wakes a parked executor, then a handle park. Workspace
/// row `nuttx-isr-wake`, built with the NuttX fixtures.
pub fn build_isr_wake_nuttx_qemu_arm() -> TestResult<&'static Path> {
    ISR_WAKE_NUTTX_QEMU_ARM_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "packages/testing/nros-tests/bins/isr-wake-nuttx-qemu-arm";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Resolve the prebuilt Phase 88.15.c logging smoke binary. Built
/// by `just nuttx build-fixtures` (folded the fixture into the same
/// parallel sweep that builds the NuttX example tree).
pub fn build_logging_smoke_nuttx_qemu_arm() -> TestResult<&'static Path> {
    LOGGING_SMOKE_NUTTX_QEMU_ARM_BINARY
        .get_or_try_init(|| {
            // phase-531 W7 — an owned-entry workspace row (issue 2448).
            const DIR: &str = "packages/testing/nros-tests/bins/logging-smoke-nuttx-qemu-arm";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// Issue 2738 -- the small-stack logging image on `qemu_cortex_a53/smp`, with
/// the log sink's buffer pool (the default). Built by the zephyr west lane
/// into `<build-root>/build-log-sink-small-stack-smp/`; consumed by
/// `tests/log_sink_small_stack.rs`.
static LOG_SINK_SMALL_STACK_SMP: OnceCell<PathBuf> = OnceCell::new();

pub fn build_log_sink_small_stack_smp() -> TestResult<&'static Path> {
    LOG_SINK_SMALL_STACK_SMP
        .get_or_try_init(|| {
            let binary =
                zephyr_build_root().join("build-log-sink-small-stack-smp/zephyr/zephyr.elf");
            // The Zephyr probe, not the generic one: a west image has no
            // `.d`-backed dependency info of its own, so the generic probe
            // compared nothing and called every image fresh.
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/log-sink-small-stack-zephyr-smp",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// #6484 -- a thread overflows its stack on purpose, on `qemu_cortex_a53/smp`,
/// where Cortex-A has no hardware guard and the nros module turns on the stack
/// sentinel. Built by the zephyr west lane into
/// `<build-root>/build-stack-overflow-sentinel-smp/`; consumed by
/// `tests/stack_overflow_guard.rs`.
static STACK_OVERFLOW_SENTINEL_SMP: OnceCell<PathBuf> = OnceCell::new();

pub fn build_stack_overflow_sentinel_smp() -> TestResult<&'static Path> {
    STACK_OVERFLOW_SENTINEL_SMP
        .get_or_try_init(|| {
            let binary =
                zephyr_build_root().join("build-stack-overflow-sentinel-smp/zephyr/zephyr.elf");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/stack-overflow-zephyr",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf;a53.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #6829 -- the sentinel image under DEFERRED logging. Built into
/// `<build-root>/build-stack-overflow-sentinel-deferred-smp/`.
static STACK_OVERFLOW_SENTINEL_DEFERRED_SMP: OnceCell<PathBuf> = OnceCell::new();

pub fn build_stack_overflow_sentinel_deferred_smp() -> TestResult<&'static Path> {
    STACK_OVERFLOW_SENTINEL_DEFERRED_SMP
        .get_or_try_init(|| {
            let binary = zephyr_build_root()
                .join("build-stack-overflow-sentinel-deferred-smp/zephyr/zephyr.elf");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/stack-overflow-zephyr",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf;a53.conf;deferred.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// #6484 -- the same image on `mps2/an385`, whose Cortex-M3 MPU gives the
/// hardware guard the nros module turns on. Built into
/// `<build-root>/build-stack-overflow-mpu/`.
static STACK_OVERFLOW_MPU: OnceCell<PathBuf> = OnceCell::new();

pub fn build_stack_overflow_mpu() -> TestResult<&'static Path> {
    STACK_OVERFLOW_MPU
        .get_or_try_init(|| {
            let binary = zephyr_build_root().join("build-stack-overflow-mpu/zephyr/zephyr.elf");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/stack-overflow-zephyr",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf;mps2.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// Issue 2738 -- the same image built with the OLD caller-stack sink buffer
/// (`legacy-sink.conf`, `CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS=0`): the negative
/// control, which must overflow.
static LOG_SINK_SMALL_STACK_LEGACY_SMP: OnceCell<PathBuf> = OnceCell::new();

pub fn build_log_sink_small_stack_legacy_smp() -> TestResult<&'static Path> {
    LOG_SINK_SMALL_STACK_LEGACY_SMP
        .get_or_try_init(|| {
            let binary =
                zephyr_build_root().join("build-log-sink-small-stack-legacy-smp/zephyr/zephyr.elf");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/log-sink-small-stack-zephyr-smp",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf;legacy-sink.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// Issue 2738 -- a thread dies holding nros_log's dispatcher on
/// `qemu_cortex_a53/smp`. Built by the zephyr west lane into
/// `<build-root>/build-log-dead-holder-smp/`; consumed by
/// `tests/log_dead_holder.rs`.
static LOG_DEAD_HOLDER_SMP: OnceCell<PathBuf> = OnceCell::new();

pub fn build_log_dead_holder_smp() -> TestResult<&'static Path> {
    LOG_DEAD_HOLDER_SMP
        .get_or_try_init(|| {
            let binary = zephyr_build_root().join("build-log-dead-holder-smp/zephyr/zephyr.elf");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/log-dead-holder-zephyr-smp",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// Issue 2762 -- thirty-two threads and a timer interrupt log at once on
/// `qemu_cortex_a53/smp`. Built by the zephyr west lane into
/// `<build-root>/build-log-stress-smp/`; consumed by `tests/log_stress.rs`.
static LOG_STRESS_SMP: OnceCell<PathBuf> = OnceCell::new();

pub fn build_log_stress_smp() -> TestResult<&'static Path> {
    LOG_STRESS_SMP
        .get_or_try_init(|| {
            let binary = zephyr_build_root().join("build-log-stress-smp/zephyr/zephyr.elf");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/log-stress-zephyr-smp",
                    lang: Some("c"),
                    rmw: Some("zenoh"),
                    conf_files: Some("prj.conf"),
                },
            )
        })
        .map(|p| p.as_path())
}

/// Cached path to the Phase 88.15.e `logging-smoke-zephyr-native-sim`
/// fixture binary (Zephyr `native_sim/native/64` running as a Linux
/// process).
static LOGGING_SMOKE_ZEPHYR_NATIVE_SIM_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Resolve the prebuilt Phase 88.15.e logging smoke binary. Built
/// by `just zephyr build-logging-smoke` (or whichever recipe wires
/// the fixture into `just zephyr build-fixtures`). The Zephyr
/// `native_sim` flow emits a Linux ELF under
/// `<zephyr-workspace>/build-logging-smoke/zephyr/zephyr.exe`.
pub fn build_logging_smoke_zephyr_native_sim() -> TestResult<&'static Path> {
    LOGGING_SMOKE_ZEPHYR_NATIVE_SIM_BINARY
        .get_or_try_init(|| {
            let binary = zephyr_build_root().join("build-logging-smoke/zephyr/zephyr.exe");
            // A west leaf like any other, so the Zephyr probe (which also makes
            // the lane call). It used the generic probe, which examines nothing
            // for a west image. Its manifest rmw label is `default`, which
            // `west_leaves` resolves to the `zenoh` coordinate. `lang: None`:
            // the row says rust while the leaf's source is C, so every API
            // crate stays watched rather than guessing which one it links.
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource {
                    dir: "packages/testing/nros-tests/bins/logging-smoke-zephyr-native-sim",
                    lang: None,
                    rmw: Some("zenoh"),
                    conf_files: None,
                },
            )
        })
        .map(|p| p.as_path())
}

static ISR_WAKE_ZEPHYR_NATIVE_SIM_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Issue 2706 -- the prebuilt `isr-wake-zephyr-native-sim` image: a Zephyr
/// timer interrupt triggers a guard condition through `trigger_from_isr`.
/// Built by the Zephyr west-leaves lane into
/// `<zephyr-workspace>/build-isr-wake/zephyr/zephyr.exe`.
pub fn build_isr_wake_zephyr_native_sim() -> TestResult<&'static Path> {
    ISR_WAKE_ZEPHYR_NATIVE_SIM_BINARY
        .get_or_try_init(|| {
            let binary = zephyr_build_root().join("build-isr-wake/zephyr/zephyr.exe");
            require_prebuilt_binary_fresh_zephyr(
                &binary,
                ZephyrLeafSource::zenoh(
                    "packages/testing/nros-tests/bins/isr-wake-zephyr-native-sim",
                    "rust",
                ),
            )
        })
        .map(|p| p.as_path())
}

/// Build the qemu-wcet-bench example and return its path (cached)
pub fn build_qemu_wcet_bench() -> TestResult<&'static Path> {
    QEMU_WCET_BENCH_BINARY
        // Phase 226.D — built into build/cargo-fixtures/baremetal.
        .get_or_try_init(|| require_qemu_baremetal_fixture("qemu-rs-wcet-bench"))
        .map(|p| p.as_path())
}

/// Build the qemu-lan9118 example and return its path (cached)
pub fn build_qemu_lan9118() -> TestResult<&'static Path> {
    QEMU_LAN9118_BINARY
        // Phase 226.D — built into build/cargo-fixtures/baremetal.
        .get_or_try_init(|| require_qemu_baremetal_fixture("qemu-rs-lan9118"))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the native-rs-talker binary path
#[rstest::fixture]
pub fn talker_binary() -> PathBuf {
    build_native_talker()
        .require("native-rs-talker")
        .to_path_buf()
}

/// rstest fixture that provides the native-rs-listener binary path
#[rstest::fixture]
pub fn listener_binary() -> PathBuf {
    build_native_listener()
        .require("native-rs-listener")
        .to_path_buf()
}

/// rstest fixture that provides the native-rs-lifecycle-node binary path
#[rstest::fixture]
pub fn lifecycle_node_binary() -> PathBuf {
    build_native_lifecycle_node()
        .require("native-rs-lifecycle-node")
        .to_path_buf()
}

/// A configured row of `examples/linux/rust/talker`, a one-node workspace
/// since phase-531 W6 (its rows are all `[[workspace_fixture]]` rows).
fn migrated_talker(
    variant: crate::fixtures::migrated_leaf::LeafVariant<'_>,
) -> TestResult<PathBuf> {
    migrated_leaf_binary("examples/linux/rust/talker", Rmw::Zenoh, variant).unwrap_or_else(|| {
        Err(TestError::BuildFailed(
            "examples/linux/rust/talker has no [[workspace_fixture]] row".to_string(),
        ))
    })
}

/// One role of the linux Rust pubsub pair under one configuration
/// (phase-535 W6): the `linux_<role>_<config>` image of the Rust workspace's
/// pubsub bringup, through `workspace_image::resolve_configured`.
fn linux_rust_pubsub_configured(
    role: crate::fixtures::workspace_image::PairRole,
    config: crate::matrix::Config,
) -> TestResult<PathBuf> {
    crate::fixtures::workspace_image::resolve_configured(
        crate::matrix::PlatformId::Linux,
        crate::matrix::Lang::Rust,
        crate::matrix::Rmw::Zenoh,
        role,
        &[config],
    )
}

/// The peer-mode talker — issue 0711.
///
/// `NROS_ZENOH_MULTICAST_TRANSPORT=1` compiles the multicast transport + scouting
/// that issue 0682 turned off for size, so `ZPICO_PEER_MODE_SUPPORTED` is true
/// and the session layer stops refusing peer mode up front. The default native
/// talker is built WITHOUT it, which is why `test_peer_mode_communication`
/// could only ever skip: the binaries it spawns are prebuilt, and no env
/// exported around the test crate can change what they were compiled with.
///
/// Row-selected rather than path-selected (issue 0517): "the talker row built
/// with this env", not "the talker's peer dir". The env is part of the group
/// signature, so the pair lands in its own artifact root and the default native
/// tree keeps its footprint.
pub fn build_native_talker_peer() -> TestResult<&'static Path> {
    NATIVE_TALKER_PEER_BINARY
        .get_or_try_init(|| {
            // phase-531 W6 — the talker is a one-node workspace; its peer row
            // is the `linux` image built with this env.
            migrated_talker(crate::fixtures::migrated_leaf::LeafVariant::Env(&[(
                "NROS_ZENOH_MULTICAST_TRANSPORT",
                "1",
            )]))
        })
        .map(|p| p.as_path())
}

/// The peer-mode listener — issue 0711. See [`build_native_talker_peer`].
///
/// The `Config::PeerMode` image of the Rust workspace's pubsub bringup
/// (`linux_listener_peer_mode`, phase-535 W6), whose `[image] env` carries the
/// knob into its own build.
pub fn build_native_listener_peer() -> TestResult<&'static Path> {
    NATIVE_LISTENER_PEER_BINARY
        .get_or_try_init(|| {
            linux_rust_pubsub_configured(
                crate::fixtures::workspace_image::PairRole::Listener,
                crate::matrix::Config::PeerMode,
            )
        })
        .map(|p| p.as_path())
}

/// The talker's `linux_tls` image: the node's `link-tls` feature on (cached).
/// The row has its own artifact root, so the standard talker binary that other
/// parallel test processes use is untouched.
pub fn build_native_talker_tls() -> TestResult<&'static Path> {
    NATIVE_TALKER_TLS_BINARY
        .get_or_try_init(|| {
            // phase-531 W6 — the talker is a one-node workspace; `link-tls` is
            // its `[image.linux_tls] node_features` (RFC-0121 D9).
            migrated_talker(crate::fixtures::migrated_leaf::LeafVariant::Image(
                "linux_tls",
            ))
        })
        .map(|p| p.as_path())
}

/// The listener's `linux_tls` image: the node's `link-tls` feature on
/// (cached). The listener is a one-node workspace (phase-535 W6), the same
/// shape as the talker's, so it resolves through the same shared route.
pub fn build_native_listener_tls() -> TestResult<&'static Path> {
    NATIVE_LISTENER_TLS_BINARY
        .get_or_try_init(|| {
            const DIR: &str = "examples/linux/rust/listener";
            migrated_leaf_binary(
                DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Image("linux_tls"),
            )
            .unwrap_or_else(|| Err(not_migrated(DIR)))
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the native-rs-talker binary path (with link-tls)
#[rstest::fixture]
pub fn talker_tls_binary() -> PathBuf {
    build_native_talker_tls()
        .require("native-rs-talker with link-tls")
        .to_path_buf()
}

/// rstest fixture that provides the native-rs-listener binary path (with link-tls)
#[rstest::fixture]
pub fn listener_tls_binary() -> PathBuf {
    build_native_listener_tls()
        .require("native-rs-listener with link-tls")
        .to_path_buf()
}

/// Build native-rs-action-server (cached)
pub fn build_native_action_server() -> TestResult<&'static Path> {
    NATIVE_ACTION_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "action-server", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build native-rs-action-client (cached)
pub fn build_native_action_client() -> TestResult<&'static Path> {
    NATIVE_ACTION_CLIENT_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "action-client", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Resolve the prebuilt `safety-chatter-talker` fixture (cached).
///
/// phase-277 W3.a: was `examples/linux/rust/talker --features safety-e2e`
/// in `target-safety/`; now a dedicated bin
/// (`packages/testing/nros-tests/bins/safety-chatter-talker`) with the
/// safety features baked, so the example manifest carries no test-only
/// features. Same behavior: Int32 on /chatter every 1 s + backend CRC attach.
pub fn build_native_talker_safety() -> TestResult<&'static Path> {
    NATIVE_TALKER_SAFETY_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/safety-chatter-talker",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/safety-chatter-talker"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

// GitHub #7297.
/// Resolve the prebuilt `e2e-fault-talker` fixture (cached): the safety
/// talker with the zenoh backend's test-only fault hook, which arms the fault
/// named on its command line for one sample.
pub fn build_native_e2e_fault_talker() -> TestResult<&'static Path> {
    NATIVE_E2E_FAULT_TALKER_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_rmw_row(
                "packages/testing/nros-tests/bins/e2e-fault-talker",
                Rmw::Zenoh,
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/e2e-fault-talker"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// GitHub #7351 -- the same talker built over Cyclone DDS (cached), for its
/// `companion` mode: the frames a Cyclone image's companion subscription is
/// checked against. Consumed by tests/safety_e2e.rs.
pub fn build_native_e2e_companion_talker_cyclonedds() -> TestResult<&'static Path> {
    NATIVE_E2E_COMPANION_TALKER_CYCLONEDDS_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_row(
                "packages/testing/nros-tests/bins/e2e-fault-talker",
                &crate::fixtures::groups::FixtureVariant::platform_rmw(Rmw::Cyclonedds)
                    .with_features_only(&["cyclonedds"]),
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/e2e-fault-talker"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Resolve the prebuilt `header-chatter-talker` fixture (cached): it also
/// publishes a NESTED `std_msgs/Header` on /header, for the declarative
/// bridge's non-flat forwarding e2e. phase-277 W3.a: was the talker `header`
/// feature build in `target-header/`; now a dedicated bin
/// (`packages/testing/nros-tests/bins/header-chatter-talker`).
pub fn build_native_talker_header() -> TestResult<&'static Path> {
    NATIVE_TALKER_HEADER_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/header-chatter-talker",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/header-chatter-talker"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// Resolve one prebuilt `contract-monitor` parity-fixture bin (cached). All
/// three binaries come from the single
/// `packages/testing/nros-tests/bins/contract-monitor` crate, so building any
/// one builds all three.
fn build_contract_monitor_bin(
    cache: &'static OnceCell<PathBuf>,
    bin_name: &str,
) -> TestResult<&'static Path> {
    cache
        .get_or_try_init(|| {
            let root = project_root();
            let dir = root.join("packages/testing/nros-tests/bins/contract-monitor");
            let profile = cargo_target_profile_dir();
            let binary = dir.join(format!("target/{profile}/{bin_name}"));
            require_prebuilt_binary_fresh(&binary)
        })
        .map(|p| p.as_path())
}

/// RFC-0052 / phase-296 W3b.4 — the rate-contract publisher bin.
pub fn build_contract_monitor_pub() -> TestResult<&'static Path> {
    build_contract_monitor_bin(&CONTRACT_MONITOR_PUB_BINARY, "contract-monitor-pub")
}

/// RFC-0052 / phase-296 W3b.5 — the age-contract subscriber bin.
pub fn build_contract_monitor_sub() -> TestResult<&'static Path> {
    build_contract_monitor_bin(&CONTRACT_MONITOR_SUB_BINARY, "contract-monitor-sub")
}

/// phase-503 — the supervised-route handler bin (its output never comes).
pub fn build_contract_monitor_route() -> TestResult<&'static Path> {
    build_contract_monitor_bin(&CONTRACT_MONITOR_ROUTE_BINARY, "contract-monitor-route")
}

/// RFC-0052 / phase-296 W3b.4/.5 — the `/diagnostics` observer bin.
pub fn build_contract_monitor_diagsink() -> TestResult<&'static Path> {
    build_contract_monitor_bin(
        &CONTRACT_MONITOR_DIAGSINK_BINARY,
        "contract-monitor-diagsink",
    )
}

/// phase-496 W1 (issue 1471) -- the monitor-capacity bin: installs `MC_ROWS`
/// rate rows through `Executor::try_set_monitor_tables` against a stated
/// `NROS_EXECUTOR_MAX_MONITORS=14` (`examples/fixtures.toml` row
/// `monitor-capacity`).
pub fn build_monitor_capacity() -> TestResult<&'static Path> {
    MONITOR_CAPACITY_BINARY
        .get_or_try_init(|| {
            let root = project_root();
            let dir = root.join("packages/testing/nros-tests/bins/monitor-capacity");
            let profile = cargo_target_profile_dir();
            require_prebuilt_binary_fresh(&dir.join(format!("target/{profile}/monitor-capacity")))
        })
        .map(|p| p.as_path())
}

/// Resolve the prebuilt `safety-chatter-listener` fixture (cached).
///
/// phase-277 W3.a: was the `safety-e2e`-gated second `main` of
/// `examples/linux/rust/listener` (built into `target-safety/`); now a
/// dedicated bin (`packages/testing/nros-tests/bins/safety-chatter-listener`)
/// so the example keeps a single cfg-free `main`. Same behavior: `.safety()`
/// subscription on /chatter logging `[SAFETY] seq_gap=.. dup=.. crc=..`.
pub fn build_native_listener_safety() -> TestResult<&'static Path> {
    NATIVE_LISTENER_SAFETY_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_sole_row(
                "packages/testing/nros-tests/bins/safety-chatter-listener",
            )?;
            let profile = cargo_target_profile_dir();
            let rel = PathBuf::from(format!("{profile}/safety-chatter-listener"));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the native-rs-talker binary path (with safety-e2e)
#[rstest::fixture]
pub fn talker_safety_binary() -> PathBuf {
    build_native_talker_safety()
        .require("native-rs-talker with safety-e2e")
        .to_path_buf()
}

/// rstest fixture that provides the native-rs-listener binary path (with safety-e2e)
#[rstest::fixture]
pub fn listener_safety_binary() -> PathBuf {
    build_native_listener_safety()
        .require("native-rs-listener with safety-e2e")
        .to_path_buf()
}

/// Build native-rs-listener with unstable-zenoh-api feature (cached)
///
/// Uses a separate `target-zero-copy` directory to avoid overwriting the
/// standard/safety listener binaries that other parallel test processes use.
/// issue 0441 — the receive-side MessageInfo observer, built PLAIN.
///
/// Pairs with [`build_message_info_observer_zero_copy`]: the two differ in
/// exactly one feature, so "both print the same `seq=`/`gid=` line" is a
/// statement about the zero-copy trampoline rather than about two unrelated
/// binaries. Replaces the zero-copy build of the listener EXAMPLE, whose output
/// was byte-identical to the plain one — the example cannot reach `MessageInfo`
/// at all (`CallbackCtx` has no accessor; the `FnMut(&M, Option<&MessageInfo>)`
/// shape lives on the executor's `.message_info()` builder).
pub fn build_message_info_observer() -> TestResult<&'static Path> {
    // RFC-0071 D19 (issue 2406) — a workspace now: one owned entry, built
    // for the plain image and for `linux_zero_copy`.
    MESSAGE_INFO_OBSERVER_BINARY
        .get_or_try_init(|| {
            migrated_leaf_binary(
                MESSAGE_INFO_OBSERVER_DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(MESSAGE_INFO_OBSERVER_DIR)))
        })
        .map(|p| p.as_path())
}

/// issue 0441 — the same observer built with `unstable-zenoh-api` (the
/// zero-copy receive path).
pub fn build_message_info_observer_zero_copy() -> TestResult<&'static Path> {
    MESSAGE_INFO_OBSERVER_ZERO_COPY_BINARY
        .get_or_try_init(|| {
            migrated_leaf_binary(
                MESSAGE_INFO_OBSERVER_DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Image("linux_zero_copy"),
            )
            .unwrap_or_else(|| Err(not_migrated(MESSAGE_INFO_OBSERVER_DIR)))
        })
        .map(|p| p.as_path())
}

/// Issue 2349 -- the same observation through the component API: the
/// workspace's `linux_component` image, whose entry is a `Component` reading
/// `CallbackCtx::message_info()`.
pub fn build_message_info_component() -> TestResult<&'static Path> {
    MESSAGE_INFO_COMPONENT_BINARY
        .get_or_try_init(|| {
            migrated_leaf_binary(
                MESSAGE_INFO_OBSERVER_DIR,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Image("linux_component"),
            )
            .unwrap_or_else(|| Err(not_migrated(MESSAGE_INFO_OBSERVER_DIR)))
        })
        .map(|p| p.as_path())
}

/// The plain observer on another backend (`linux_cyclonedds`, `linux_xrce`):
/// what that backend delivers as a sample's source stamp. Zenoh is
/// [`build_message_info_observer`].
pub fn build_message_info_observer_rmw(rmw: Rmw) -> TestResult<PathBuf> {
    migrated_leaf_binary(
        MESSAGE_INFO_OBSERVER_DIR,
        rmw,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
    )
    .unwrap_or_else(|| Err(not_migrated(MESSAGE_INFO_OBSERVER_DIR)))
}

/// GitHub #7452 — the Rust burst program over Cyclone DDS, row
/// `subscription-burst-rust-cyclonedds`.
pub fn build_subscription_burst_rust_cyclonedds() -> TestResult<PathBuf> {
    const DIR: &str = "packages/testing/nros-tests/bins/subscription-burst-rust";
    migrated_leaf_binary(
        DIR,
        Rmw::Cyclonedds,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
    )
    .unwrap_or_else(|| Err(not_migrated(DIR)))
}

const MESSAGE_INFO_OBSERVER_DIR: &str = "packages/testing/nros-tests/bins/message-info-observer";

/// A resolver that expects a migrated workspace found `[[fixture]]` rows.
fn not_migrated(dir: &str) -> TestError {
    TestError::BuildFailed(format!(
        "{dir} is resolved through its [[workspace_fixture]] rows, and the manifest \
         has none (or still has a [[fixture]] row for it)"
    ))
}

/// rstest fixture that provides the native-rs-action-server binary path
#[rstest::fixture]
pub fn action_server_binary() -> PathBuf {
    build_native_action_server()
        .require("native-rs-action-server")
        .to_path_buf()
}

/// rstest fixture that provides the native-rs-action-client binary path
#[rstest::fixture]
pub fn action_client_binary() -> PathBuf {
    build_native_action_client()
        .require("native-rs-action-client")
        .to_path_buf()
}

/// Build native-rs-service-server (cached)
pub fn build_native_service_server() -> TestResult<&'static Path> {
    NATIVE_SERVICE_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "service-server", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build native-rs-service-client (cached)
pub fn build_native_service_client() -> TestResult<&'static Path> {
    NATIVE_SERVICE_CLIENT_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "service-client", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// The linux Rust callback-receive service client (cached, RFC-0041 / Phase
/// 239): the owned entry of its one-package workspace's `linux` image.
pub fn build_native_service_client_callback() -> TestResult<&'static Path> {
    NATIVE_SERVICE_CLIENT_CALLBACK_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/service-client-callback"))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the native-rs-service-server binary path
#[rstest::fixture]
pub fn service_server_binary() -> PathBuf {
    build_native_service_server()
        .require("native-rs-service-server")
        .to_path_buf()
}

/// rstest fixture that provides the native-rs-service-client binary path
#[rstest::fixture]
pub fn service_client_binary() -> PathBuf {
    build_native_service_client()
        .require("native-rs-service-client")
        .to_path_buf()
}

/// The linux Rust custom-msg example (cached).
pub fn build_native_custom_msg() -> TestResult<&'static Path> {
    NATIVE_CUSTOM_MSG_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/custom-msg"))
        .map(|p| p.as_path())
}

/// The linux Rust custom-msg example (uncached, for serialization tests).
pub fn build_native_custom_msg_no_zenoh() -> TestResult<PathBuf> {
    linux_rust_owned_entry("examples/linux/rust/custom-msg")
}

/// rstest fixture that provides the native-rs-custom-msg binary path (with zenoh)
#[rstest::fixture]
pub fn custom_msg_binary() -> PathBuf {
    build_native_custom_msg()
        .require("native-rs-custom-msg")
        .to_path_buf()
}

/// The bare-metal Rust talker witness (cached).
///
/// phase-531 W6 — `examples/mps2-an385-baremetal/rust/talker` is a
/// one-package workspace (RFC-0122 D3): its image is a `[[workspace_fixture]]`
/// row, and the binary is the generated `mps2_an385_baremetal_entry` under the
/// witness's own `target-fixtures/`, no longer `qemu-bsp-talker` in the shared
/// `build/cargo-fixtures/baremetal` group.
pub fn build_qemu_bsp_talker() -> TestResult<&'static Path> {
    const LEAF: &str = "examples/mps2-an385-baremetal/rust/talker";
    QEMU_BSP_TALKER_BINARY
        .get_or_try_init(|| {
            migrated_leaf_binary(
                LEAF,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| {
                Err(TestError::BuildFailed(format!(
                    "{LEAF}: no [[workspace_fixture]] row in examples/fixtures.toml"
                )))
            })
        })
        .map(|p| p.as_path())
}

/// Phase 244.D1 — resolve the prebuilt bare-metal `nros::main!()` BoardEntry
/// E2E fixture (`packages/testing/nros-tests/bins/qemu-baremetal-main-e2e/`).
/// A one-package workspace since phase-531 W7: the bringup's
/// `[image.mps2-an385-baremetal]` names the package as its OWNED entry
/// (RFC-0071 D19), so it is resolved through its workspace row. No caching
/// needed — it only stats a path.
pub fn qemu_baremetal_main_e2e_binary() -> TestResult<PathBuf> {
    const DIR: &str = "packages/testing/nros-tests/bins/qemu-baremetal-main-e2e";
    migrated_leaf_binary(
        DIR,
        Rmw::Zenoh,
        crate::fixtures::migrated_leaf::LeafVariant::Plain,
    )
    .unwrap_or_else(|| Err(not_migrated(DIR)))
}

/// Issue 1512 — a C or C++ bare-metal image for `case` (`c/talker`,
/// `cpp/action-server`, …), resolved from its `[[workspace_fixture]]` row
/// ([`migrated_leaf_binary`]).
///
/// The talkers are witnesses, one-package workspaces under
/// `examples/mps2-an385-baremetal/<lang>/talker` (phase-553 W5). Every other
/// role is a `baremetal_<role>` image of `examples/workspaces/<lang>`'s
/// bringup for its workload, beside the RTOS images of the same components:
/// the board takes each image's identity at run time, so a bringup's images
/// share one configure (issue 2555).
pub fn qemu_baremetal_capi_binary(case: &str) -> TestResult<PathBuf> {
    use crate::fixtures::migrated_leaf::LeafVariant;
    let Some((lang, role)) = case.split_once('/') else {
        return Err(TestError::BuildFailed(format!(
            "bare-metal C/C++ case `{case}` is not `<lang>/<role>`"
        )));
    };
    if role == "talker" {
        let leaf = format!("examples/mps2-an385-baremetal/{case}");
        return migrated_leaf_binary(&leaf, Rmw::Zenoh, LeafVariant::Plain)
            .unwrap_or_else(|| Err(not_migrated(&leaf)));
    }
    let ws = format!("examples/workspaces/{lang}");
    let image = format!("baremetal_{}", role.replace('-', "_"));
    migrated_leaf_binary(&ws, Rmw::Zenoh, LeafVariant::Image(&image))
        .unwrap_or_else(|| Err(not_migrated(&ws)))
}

// Phase 169.4 — bare-metal DDS fixture builders deleted with the
// Rust DDS examples (Phase 169.2).
/// rstest fixture that provides the bare-metal Rust talker witness's image
#[rstest::fixture]
pub fn qemu_bsp_talker_binary() -> PathBuf {
    build_qemu_bsp_talker()
        .require("baremetal-rust-zenoh-talker")
        .to_path_buf()
}

// ═══════════════════════════════════════════════════════════════════════════
// Serial Example Builders (QEMU bare-metal, cross-compiled)
// ═══════════════════════════════════════════════════════════════════════════

/// phase-535 W6 (RFC-0122 D2) — a bare-metal image over UART0: the
/// `Config::Serial` cell's role, built from the Rust workspace's pubsub
/// bringup (`baremetal_<role>[_xrce]_serial`).
fn qemu_baremetal_serial_image(
    role: crate::fixtures::workspace_image::PairRole,
    rmw: crate::matrix::Rmw,
) -> TestResult<PathBuf> {
    use crate::matrix::{Config, Lang, PlatformId};
    crate::fixtures::workspace_image::resolve_configured(
        PlatformId::QemuBaremetal,
        Lang::Rust,
        rmw,
        role,
        &[Config::Serial],
    )
}

/// Build qemu-serial-talker (cached)
pub fn build_qemu_serial_talker() -> TestResult<&'static Path> {
    QEMU_SERIAL_TALKER_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_serial_image(
                crate::fixtures::workspace_image::PairRole::Talker,
                crate::matrix::Rmw::Zenoh,
            )
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the qemu-serial-talker binary path
#[rstest::fixture]
pub fn qemu_serial_talker_binary() -> PathBuf {
    build_qemu_serial_talker()
        .require("qemu-serial-talker")
        .to_path_buf()
}

/// Build qemu-serial-listener (cached)
pub fn build_qemu_serial_listener() -> TestResult<&'static Path> {
    QEMU_SERIAL_LISTENER_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_serial_image(
                crate::fixtures::workspace_image::PairRole::Listener,
                crate::matrix::Rmw::Zenoh,
            )
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the qemu-serial-listener binary path
#[rstest::fixture]
pub fn qemu_serial_listener_binary() -> PathBuf {
    build_qemu_serial_listener()
        .require("qemu-serial-listener")
        .to_path_buf()
}

/// Phase 207 — the bare-metal XRCE talker over UART0 (cached): the
/// `(QemuBaremetal, Rust, Xrce, Pubsub) + Serial` cell's talker image. Built by
/// `just qemu build-fixtures`; this is the resolve step.
pub fn build_qemu_talker_xrce() -> TestResult<&'static Path> {
    QEMU_TALKER_XRCE_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_serial_image(
                crate::fixtures::workspace_image::PairRole::Talker,
                crate::matrix::Rmw::Xrce,
            )
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the qemu-talker-xrce binary path.
#[rstest::fixture]
pub fn qemu_talker_xrce_binary() -> PathBuf {
    build_qemu_talker_xrce()
        .require("qemu-talker-xrce")
        .to_path_buf()
}

// ═══════════════════════════════════════════════════════════════════════════
// RTIC Example Builders (native host)
//
// phase-337 W7.a — the cross-compiled STM32F4 half of this block went with the
// board. Its six accessors had ZERO callers once `stm32f4_rtic_main_macro.rs`
// was deleted, which is the same "resolver nobody calls" shape as #222/#328.
// ═══════════════════════════════════════════════════════════════════════════

/// Cached path to the native rtic-talker binary
static NATIVE_RTIC_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native rtic-listener binary
static NATIVE_RTIC_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native rtic-service-server binary
static NATIVE_RTIC_SERVICE_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native rtic-service-client binary
static NATIVE_RTIC_SERVICE_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native rtic-action-server binary
static NATIVE_RTIC_ACTION_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the native rtic-action-client binary
static NATIVE_RTIC_ACTION_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// The native rtic-talker (cached)
pub fn build_native_rtic_talker() -> TestResult<&'static Path> {
    NATIVE_RTIC_TALKER_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/talker-rtic"))
        .map(|p| p.as_path())
}

/// The native rtic-listener (cached)
pub fn build_native_rtic_listener() -> TestResult<&'static Path> {
    NATIVE_RTIC_LISTENER_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/listener-rtic"))
        .map(|p| p.as_path())
}

/// The native rtic-service-server (cached)
pub fn build_native_rtic_service_server() -> TestResult<&'static Path> {
    NATIVE_RTIC_SERVICE_SERVER_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/service-server-rtic"))
        .map(|p| p.as_path())
}

/// The native rtic-service-client (cached)
pub fn build_native_rtic_service_client() -> TestResult<&'static Path> {
    NATIVE_RTIC_SERVICE_CLIENT_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/service-client-rtic"))
        .map(|p| p.as_path())
}

/// The native rtic-action-server (cached)
pub fn build_native_rtic_action_server() -> TestResult<&'static Path> {
    NATIVE_RTIC_ACTION_SERVER_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/action-server-rtic"))
        .map(|p| p.as_path())
}

/// The native rtic-action-client (cached)
pub fn build_native_rtic_action_client() -> TestResult<&'static Path> {
    NATIVE_RTIC_ACTION_CLIENT_BINARY
        .get_or_try_init(|| linux_rust_owned_entry("examples/linux/rust/action-client-rtic"))
        .map(|p| p.as_path())
}

// ═══════════════════════════════════════════════════════════════════════════
// XRCE-DDS Example Builders
// ═══════════════════════════════════════════════════════════════════════════

/// Build the xrce-talker example binary (cached).
pub fn build_xrce_talker() -> TestResult<&'static Path> {
    XRCE_TALKER_BINARY
        .get_or_try_init(|| build_example_rmw("linux/rust/talker", "talker", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// Build the xrce-listener example binary (cached).
pub fn build_xrce_listener() -> TestResult<&'static Path> {
    XRCE_LISTENER_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "listener", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the xrce-talker binary path.
#[rstest::fixture]
pub fn xrce_talker_binary() -> PathBuf {
    build_xrce_talker().require("xrce-talker").to_path_buf()
}

/// rstest fixture that provides the xrce-listener binary path.
#[rstest::fixture]
pub fn xrce_listener_binary() -> PathBuf {
    build_xrce_listener().require("xrce-listener").to_path_buf()
}

/// Resolve the prebuilt px4-stub example binary (Phase 233.4). Built by
/// `just px4 build-fixtures` to `examples/px4/rust/companion/px4-stub/target-xrce/`.
pub fn build_px4_stub() -> TestResult<&'static Path> {
    PX4_STUB_BINARY
        .get_or_try_init(|| {
            let dir = "px4/rust/companion/px4-stub";
            crate::fixtures::lane::require_coord_in_lane(&px4_companion_coord(), dir)?;
            build_example_rmw(dir, "px4-stub", Rmw::Xrce)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the px4-stub binary path.
#[rstest::fixture]
pub fn px4_stub_binary() -> PathBuf {
    build_px4_stub().require("px4-stub").to_path_buf()
}

/// The coordinate of the px4 companion leaves — issue 0658 follow-up.
///
/// `examples/px4/rust/companion/*` has NO `[[fixture]]` row: it is built by
/// `just px4 build-fixtures`, in its own lane, behind its own SDK
/// prerequisites. `attribute_path` therefore cannot place it, and the lane
/// machinery's rule for an unattributable path is deliberately "never skip" —
/// so under a narrowed lane these leaves reported STALE (a hard failure)
/// instead of "not in this lane".
///
/// That is the right rule and the wrong outcome. `require_coord_in_lane` exists
/// for exactly this case — "a resolver that selected its row by configuration
/// knows the coordinate outright" — so state the coordinate here rather than
/// relaxing attribution or inventing a manifest row for a lane that does not
/// build from the manifest.
///
/// ONE spelling for both leaves: two accessors drifting apart is how the
/// `[SKIPPED]` literal reached five call sites (issue 0658).
fn px4_companion_coord() -> crate::fixtures::lane::Coord {
    (
        "px4".to_string(),
        "rust".to_string(),
        Rmw::Xrce.coord_token().to_string(),
    )
}

/// Resolve the prebuilt px4 offboard-companion example binary (Phase 233.4).
pub fn build_px4_companion() -> TestResult<&'static Path> {
    PX4_COMPANION_BINARY
        .get_or_try_init(|| {
            let dir = "px4/rust/companion/offboard-companion";
            crate::fixtures::lane::require_coord_in_lane(&px4_companion_coord(), dir)?;
            build_example_rmw(dir, "offboard-companion", Rmw::Xrce)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the px4 offboard-companion binary path.
#[rstest::fixture]
pub fn px4_companion_binary() -> PathBuf {
    build_px4_companion()
        .require("px4 offboard-companion")
        .to_path_buf()
}

/// Build the xrce-service-server example binary (cached).
pub fn build_xrce_service_server() -> TestResult<&'static Path> {
    XRCE_SERVICE_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "service-server", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// Build the xrce-service-client example binary (cached).
pub fn build_xrce_service_client() -> TestResult<&'static Path> {
    XRCE_SERVICE_CLIENT_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "service-client", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the xrce-service-server binary path.
#[rstest::fixture]
pub fn xrce_service_server_binary() -> PathBuf {
    build_xrce_service_server()
        .require("xrce-service-server")
        .to_path_buf()
}

/// rstest fixture that provides the xrce-service-client binary path.
#[rstest::fixture]
pub fn xrce_service_client_binary() -> PathBuf {
    build_xrce_service_client()
        .require("xrce-service-client")
        .to_path_buf()
}

/// issue 2088 — the `service-info-server` bin built for XRCE: an AddTwoInts
/// server registered through `create_service_with_info`, printing each
/// request's `ServiceInfo::request_id`
/// ([`crate::output::SERVICE_INFO_LOG_PREFIX`]). A bin rather than the
/// service-server example because `CallbackCtx` exposes no `ServiceInfo`.
pub fn build_xrce_service_info_server() -> TestResult<&'static Path> {
    static XRCE_BIN: OnceCell<PathBuf> = OnceCell::new();
    XRCE_BIN
        .get_or_try_init(|| {
            // phase-531 W7 — a one-package workspace whose images build the
            // OWNED entry (RFC-0071 D19).
            let dir = "packages/testing/nros-tests/bins/service-info-server";
            migrated_leaf_binary(
                dir,
                Rmw::Xrce,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// issue 2136 — the `service-info-client` bin built for zenoh: an AddTwoInts
/// client that waits each reply out with `Promise::wait_with_info` and prints
/// its `ServiceInfo` ([`crate::output::RESPONSE_INFO_LOG_PREFIX`]). A bin
/// rather than the service-client example because the Node API hands a reply
/// to its callback without its `ServiceInfo`.
pub fn build_zenoh_service_info_client() -> TestResult<&'static Path> {
    static ZENOH_BIN: OnceCell<PathBuf> = OnceCell::new();
    ZENOH_BIN
        .get_or_try_init(|| {
            // phase-531 W7 — a one-package workspace whose image builds the
            // OWNED entry (RFC-0071 D19).
            let dir = "packages/testing/nros-tests/bins/service-info-client";
            migrated_leaf_binary(
                dir,
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
            )
            .unwrap_or_else(|| Err(not_migrated(dir)))
        })
        .map(|p| p.as_path())
}

/// issue 2163 — the `constrained-link-probe` bin, one zenoh image per
/// `graph_discovery` setting: `linux` keeps the graph cache, `linux_no_graph`
/// compiles it out (phase-473 W1). Both late-join a latched publisher and print
/// `CLP_RECEIVED <n>` per sample, then the graph answer.
pub fn build_zenoh_constrained_link_probe(graph_discovery: bool) -> TestResult<&'static Path> {
    static WITH_GRAPH: OnceCell<PathBuf> = OnceCell::new();
    static NO_GRAPH: OnceCell<PathBuf> = OnceCell::new();
    let (cell, image) = if graph_discovery {
        (&WITH_GRAPH, "linux")
    } else {
        (&NO_GRAPH, "linux_no_graph")
    };
    cell.get_or_try_init(|| {
        // phase-531 W7 — a one-package workspace whose images build the
        // OWNED entry (RFC-0071 D19).
        let dir = "packages/testing/nros-tests/bins/constrained-link-probe";
        migrated_leaf_binary(
            dir,
            Rmw::Zenoh,
            crate::fixtures::migrated_leaf::LeafVariant::Image(image),
        )
        .unwrap_or_else(|| Err(not_migrated(dir)))
    })
    .map(|p| p.as_path())
}

/// rstest fixture that provides the zenoh service-info-client binary path.
#[rstest::fixture]
pub fn zenoh_service_info_client_binary() -> PathBuf {
    build_zenoh_service_info_client()
        .require("zenoh service-info-client")
        .to_path_buf()
}

/// rstest fixture that provides the XRCE service-info-server binary path.
#[rstest::fixture]
pub fn xrce_service_info_server_binary() -> PathBuf {
    build_xrce_service_info_server()
        .require("xrce service-info-server")
        .to_path_buf()
}

/// Build the xrce-action-server example binary (cached).
pub fn build_xrce_action_server() -> TestResult<&'static Path> {
    XRCE_ACTION_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "action-server", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// Build the xrce-action-client example binary (cached).
pub fn build_xrce_action_client() -> TestResult<&'static Path> {
    XRCE_ACTION_CLIENT_BINARY
        .get_or_try_init(|| linux_pair_image("rust", "action-client", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the xrce-action-server binary path.
#[rstest::fixture]
pub fn xrce_action_server_binary() -> PathBuf {
    build_xrce_action_server()
        .require("xrce-action-server")
        .to_path_buf()
}

/// rstest fixture that provides the xrce-action-client binary path.
#[rstest::fixture]
pub fn xrce_action_client_binary() -> PathBuf {
    build_xrce_action_client()
        .require("xrce-action-client")
        .to_path_buf()
}

/// The XRCE talker that runs over a serial link (phase-535 W6, RFC-0122 D2).
///
/// On linux a serial link is not a build CONFIGURATION: the locator is runtime
/// env, and the XRCE backend's session routes a `serial://<path>` locator to
/// its POSIX serial transport. So the serial cases run the plain XRCE talker
/// with `NROS_LOCATOR=serial://<pty>`, and the `serial-talker` leaf retired.
pub fn build_xrce_serial_talker() -> TestResult<&'static Path> {
    build_xrce_talker()
}

/// The XRCE listener that runs over a serial link: the plain workspace XRCE
/// listener image (see [`build_xrce_serial_talker`]).
pub fn build_xrce_serial_listener() -> TestResult<&'static Path> {
    build_xrce_listener()
}

/// rstest fixture that provides the xrce-serial-talker binary path.
#[rstest::fixture]
pub fn xrce_serial_talker_binary() -> PathBuf {
    build_xrce_serial_talker()
        .require("xrce-serial-talker")
        .to_path_buf()
}

/// rstest fixture that provides the xrce-serial-listener binary path.
#[rstest::fixture]
pub fn xrce_serial_listener_binary() -> PathBuf {
    build_xrce_serial_listener()
        .require("xrce-serial-listener")
        .to_path_buf()
}

/// Build the xrce-large-msg-test example binary (cached).
pub fn build_xrce_large_msg_test() -> TestResult<&'static Path> {
    XRCE_LARGE_MSG_TEST_BINARY
        .get_or_try_init(|| {
            build_test_fixture("nros-bench/large-msg-xrce", "xrce-large-msg-test", None)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the xrce-large-msg-test binary path.
#[cfg(test)]
mod fixture_absence_class_tests {
    use super::*;

    /// Issue 0584 part 2 — an absent fixture is a SKIP only when nothing
    /// promised it. The two arms are the whole point of the change, so both are
    /// asserted; testing only the panic would let the ungated arm rot into a
    /// hard failure and break every developer's bare `cargo nextest`.
    ///
    /// `require_prebuilt_binary_checks` is the shared resolver — the sibling
    /// `build_*` helpers all funnel through it, which is why the panic lives
    /// there and not at the ~500 call sites that launder its `Err` into
    /// `[SKIPPED] … not prebuilt`.
    ///
    /// Issue 1313 — both arms now INJECT the gate context through
    /// [`AbsenceEnv`] instead of writing it into the process environment. They
    /// are the two arms of one branch, so each had to set what the other had to
    /// clear, and under plain `cargo test -p nros-tests --lib` (one process,
    /// cases on threads) they clobbered each other: 49 of 60 runs failed with
    /// the filter narrowed to the pair, in both directions. The resolver is
    /// still the real one — that part was never the problem.
    #[test]
    fn ungated_absence_is_a_recoverable_error() {
        let missing = std::path::Path::new("/nonexistent/nros-fixture-absence-probe");
        let got = require_prebuilt_binary_checks_in(
            missing,
            AbsenceEnv {
                gate_promised: false,
            },
        );
        assert!(
            matches!(&got, Err(crate::TestError::FixtureNotBuilt(_))),
            "ungated: expected a recoverable BuildFailed, got {got:?}"
        );
    }

    /// Issue 1903 — the gated panic names the SITE's remedy, not a fixed
    /// `just build-test-fixtures` that may not build the artifact at all.
    #[test]
    #[should_panic(expected = "Build it:   just some-module produce-this-artifact")]
    fn gated_absence_names_the_sites_remedy() {
        let missing = std::path::Path::new("/nonexistent/nros-fixture-absence-remedy-probe");
        let _ = absent_fixture_verdict_in(
            missing,
            "just some-module produce-this-artifact",
            AbsenceEnv {
                gate_promised: true,
            },
        );
    }

    #[test]
    #[should_panic(expected = "MISSING for an in-lane coordinate")]
    fn gated_absence_is_a_hard_failure() {
        let missing = std::path::Path::new("/nonexistent/nros-fixture-absence-probe");
        let _ = require_prebuilt_binary_checks_in(
            missing,
            AbsenceEnv {
                gate_promised: true,
            },
        );
    }

    /// Injecting the decision's inputs must not mean NOTHING checks that a real
    /// run derives them — that is issue 0196's shape in miniature, and it is the
    /// cost the two arms above would otherwise pay for becoming hermetic.
    ///
    /// So this covers [`AbsenceEnv::from_process_env`] in a CHILD process: the
    /// environment is supplied by `Command::env`, which is the safe way to write
    /// one, and this process never calls `set_var`. No compilation happens —
    /// `current_exe()` is the test binary cargo already built (CLAUDE.md: no
    /// compilation inside tests).
    ///
    /// One recursive test rather than a test plus a probe, because a probe
    /// `#[test]` that only prints is exactly what `check-no-vacuous-tests`
    /// forbids: both branches below assert.
    #[test]
    fn from_process_env_reads_the_two_gate_variables() {
        const MARKER: &str = "NROS_ABSENCE_ENV_EXPECT";

        // Child branch: assert that what we derived is what the parent asked
        // for: the gate as one `0`/`1` digit.
        if let Some(want) = std::env::var_os(MARKER) {
            let want = want.to_string_lossy().into_owned();
            let got = AbsenceEnv::from_process_env();
            let expect = AbsenceEnv {
                gate_promised: want.starts_with('1'),
            };
            assert_eq!(
                got,
                expect,
                "AbsenceEnv::from_process_env misread the environment \
                 (marker {want}): NROS_TEST_SCOPE={:?} NROS_TEST_COORDS={:?}",
                std::env::var_os("NROS_TEST_SCOPE"),
                std::env::var_os("NROS_TEST_COORDS"),
            );
            return;
        }

        // Parent branch: every combination that changes the answer. Both gate
        // variables are covered separately — `gate_promised_fixtures` is an OR,
        // so testing one of them would leave the other free to be deleted.
        let exe = std::env::current_exe().expect("current_exe");
        let cases: [(&str, &[(&str, &str)]); 3] = [
            ("0", &[]),
            ("1", &[("NROS_TEST_SCOPE", "linux")]),
            ("1", &[("NROS_TEST_COORDS", "/dev/null")]),
        ];
        for (want, vars) in cases {
            let mut cmd = std::process::Command::new(&exe);
            cmd.args([
                "--exact",
                "fixtures::binaries::fixture_absence_class_tests::\
                 from_process_env_reads_the_two_gate_variables",
                "--nocapture",
            ]);
            for k in ["NROS_TEST_SCOPE", "NROS_TEST_COORDS"] {
                cmd.env_remove(k);
            }
            cmd.env(MARKER, want);
            for (k, v) in vars {
                cmd.env(k, v);
            }
            let out = cmd.output().expect("re-exec the test binary");
            assert!(
                out.status.success(),
                "child with {vars:?} expecting {want} failed:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
            // A filter that selects NOTHING is a libtest SUCCESS (`0 passed`),
            // so the exit status alone would pass with the child never running
            // the assertion — the vacuous-gate shape this repo keeps paying for.
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                text.contains("1 passed"),
                "the child ran no test, so nothing was asserted — the `--exact` \
                 filter no longer names this function:\n{text}"
            );
        }
    }
}

/// Phase 150.F — "binary not prebuilt" is an unmet precondition
/// (nobody ran `just build-test-fixtures`), not a test-logic failure,
/// so `RequireFixture::require` reports it as `[UNMET PRECONDITION]`
/// — still a red (issue 1758), but one that names the missing build.
/// Any OTHER build error (e.g. the fixture crate genuinely failing to
/// compile) panics with the resolver's error.
#[rstest::fixture]
pub fn xrce_large_msg_test_binary() -> PathBuf {
    build_xrce_large_msg_test()
        .require("xrce-large-msg-test")
        .to_path_buf()
}

// ═══════════════════════════════════════════════════════════════════════════
// Stress Test & Large Message Builders
// ═══════════════════════════════════════════════════════════════════════════

/// Build the zenoh-stress-test binary (cached).
///
/// The PLAIN row of a two-row leaf; `build_test_fixture` selects it by row
/// rather than by path (issue 0517 step 3 — see the guard there).
pub fn build_zenoh_stress_test() -> TestResult<&'static Path> {
    ZENOH_STRESS_TEST_BINARY
        .get_or_try_init(|| {
            build_test_fixture("nros-bench/stress-zenoh", "zenoh-stress-test", None)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the zenoh-stress-test binary path.
/// See `xrce_large_msg_test_binary` for the not-prebuilt → skip
/// rationale (Phase 150.F).
#[rstest::fixture]
pub fn zenoh_stress_test_binary() -> PathBuf {
    build_zenoh_stress_test()
        .require("zenoh-stress-test")
        .to_path_buf()
}

/// Build the zenoh-stress-test binary with large subscriber buffer (8192B, cached).
///
/// Uses `NROS_SUBSCRIBER_BUFFER_BYTES=8192`. The separation from its plain
/// sibling is the row's own cargo group, not the `target-large-buf` directory
/// this comment used to name — issue 0517 step 3 deleted that column.
pub fn build_zenoh_stress_test_large_buf() -> TestResult<&'static Path> {
    ZENOH_STRESS_TEST_LARGE_BUF_BINARY
        .get_or_try_init(|| {
            // The one row the selector needs `env` for: it is otherwise
            // identical to its plain sibling (issue 0517).
            let row = crate::fixtures::groups::select_row(
                "packages/testing/nros-bench/stress-zenoh",
                &crate::fixtures::groups::FixtureVariant::plain()
                    .with_env(&[("NROS_SUBSCRIBER_BUFFER_BYTES", "8192")]),
            )?;
            let rel = PathBuf::from(format!("{}/zenoh-stress-test", cargo_target_profile_dir()));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the zenoh-stress-test binary path (large subscriber buffer).
#[rstest::fixture]
pub fn zenoh_stress_test_large_buf_binary() -> PathBuf {
    build_zenoh_stress_test_large_buf()
        .require("zenoh-stress-test (large-buf)")
        .to_path_buf()
}

/// The zenoh-stress-test binary built single-threaded (cached).
///
/// GitHub #6623 -- `NROS_ZENOH_MULTI_THREAD=0`: zenoh-pico runs in CALLER mode,
/// so the executor reads the link inside `spin_once`. Selected by its row's
/// `env`, like the large-buffer sibling above.
pub fn build_zenoh_stress_test_single_thread() -> TestResult<&'static Path> {
    ZENOH_STRESS_TEST_SINGLE_THREAD_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_row(
                "packages/testing/nros-bench/stress-zenoh",
                &crate::fixtures::groups::FixtureVariant::plain()
                    .with_env(&[("NROS_ZENOH_MULTI_THREAD", "0")]),
            )?;
            let rel = PathBuf::from(format!("{}/zenoh-stress-test", cargo_target_profile_dir()));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the single-threaded zenoh-stress-test binary.
#[rstest::fixture]
pub fn zenoh_stress_test_single_thread_binary() -> PathBuf {
    build_zenoh_stress_test_single_thread()
        .require("zenoh-stress-test (single-thread)")
        .to_path_buf()
}

/// Build the xrce-stress-test binary (cached).
///
/// Issue 3075 — the row states `rmw = "xrce"` (its build links
/// `nros-rmw-xrce-cffi`), so it is selected as a `platform_rmw` row: a
/// `plain()` selector names `rmw = ""`, which is the zenoh-lane coordinate
/// the row no longer claims.
pub fn build_xrce_stress_test() -> TestResult<&'static Path> {
    XRCE_STRESS_TEST_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_row(
                "packages/testing/nros-bench/stress-xrce",
                &crate::fixtures::groups::FixtureVariant::platform_rmw(Rmw::Xrce),
            )?;
            let rel = PathBuf::from(format!("{}/xrce-stress-test", cargo_target_profile_dir()));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the xrce-stress-test binary path.
/// See `xrce_large_msg_test_binary` for the not-prebuilt → skip
/// rationale (Phase 150.F).
#[rstest::fixture]
pub fn xrce_stress_test_binary() -> PathBuf {
    build_xrce_stress_test()
        .require("xrce-stress-test")
        .to_path_buf()
}

/// Build the xrce-stress-test binary with a large receive ring (8192B, cached).
///
/// phase-384 W2. Uses `NROS_XRCE_BUFFER_BYTES=8192`, mirroring the
/// `NROS_SUBSCRIBER_BUFFER_BYTES` row for stress-zenoh. The XRCE ring entry is
/// a fixed `uint8_t data[XRCE_BUFFER_SIZE]` (`nros-rmw-xrce/src/internal.h`), so
/// the caller's own `RX_BUF` cannot raise it — this env knob is the only lever,
/// and this row is what proves it works.
pub fn build_xrce_stress_test_large_buf() -> TestResult<&'static Path> {
    XRCE_STRESS_TEST_LARGE_BUF_BINARY
        .get_or_try_init(|| {
            let row = crate::fixtures::groups::select_row(
                "packages/testing/nros-bench/stress-xrce",
                &crate::fixtures::groups::FixtureVariant::platform_rmw(Rmw::Xrce)
                    .with_env(&[("NROS_XRCE_BUFFER_BYTES", "8192")]),
            )?;
            let rel = PathBuf::from(format!("{}/xrce-stress-test", cargo_target_profile_dir()));
            require_prebuilt_row_binary_fresh(row, &rel)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the xrce-stress-test binary path (large receive ring).
#[rstest::fixture]
pub fn xrce_stress_test_large_buf_binary() -> PathBuf {
    build_xrce_stress_test_large_buf()
        .require("xrce-stress-test (large-buf)")
        .to_path_buf()
}

/// Build qemu-bsp-large-msg-test (cached).
pub fn build_qemu_large_msg_test() -> TestResult<&'static Path> {
    QEMU_LARGE_MSG_TEST_BINARY
        // phase-531 W7 — an owned-entry workspace row; its bin keeps its name.
        .get_or_try_init(|| {
            migrated_leaf_binary_named(
                "packages/testing/nros-bench/large-msg-baremetal",
                Rmw::Zenoh,
                crate::fixtures::migrated_leaf::LeafVariant::Plain,
                "qemu-bsp-large-msg-test",
            )
            .unwrap_or_else(|| {
                Err(not_migrated(
                    "packages/testing/nros-bench/large-msg-baremetal",
                ))
            })
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the qemu-bsp-large-msg-test binary path.
#[rstest::fixture]
pub fn qemu_large_msg_test_binary() -> PathBuf {
    build_qemu_large_msg_test()
        .require("qemu-bsp-large-msg-test")
        .to_path_buf()
}

// ═══════════════════════════════════════════════════════════════════════════
// C Example Builders (CMake-based)
// ═══════════════════════════════════════════════════════════════════════════

/// Build c-talker example (cached)
pub fn build_c_talker() -> TestResult<&'static Path> {
    C_TALKER_BINARY
        .get_or_try_init(|| build_example_cmake_rmw("linux/c/talker", "c_talker", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build c-listener example (cached)
pub fn build_c_listener() -> TestResult<&'static Path> {
    C_LISTENER_BINARY
        .get_or_try_init(|| linux_pair_image("c", "listener", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the c-talker binary path
#[rstest::fixture]
pub fn c_talker_binary() -> PathBuf {
    build_c_talker().require("c-talker").to_path_buf()
}

/// rstest fixture that provides the c-listener binary path
#[rstest::fixture]
pub fn c_listener_binary() -> PathBuf {
    build_c_listener().require("c-listener").to_path_buf()
}

/// Build c-service-server example (cached)
pub fn build_c_service_server() -> TestResult<&'static Path> {
    C_SERVICE_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("c", "service-server", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build c-service-client example (cached)
pub fn build_c_service_client() -> TestResult<&'static Path> {
    C_SERVICE_CLIENT_BINARY
        .get_or_try_init(|| linux_pair_image("c", "service-client", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build c-service-client-callback example (cached, RFC-0041 / Phase 239)
pub fn build_c_service_client_callback() -> TestResult<&'static Path> {
    C_SERVICE_CLIENT_CALLBACK_BINARY
        .get_or_try_init(|| linux_pair_image("c", "service-client-callback", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build c-action-server example (cached)
pub fn build_c_action_server() -> TestResult<&'static Path> {
    C_ACTION_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("c", "action-server", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build the raw-goal wire probe (cached).
///
/// Issue 0454 / phase-354 W3 — the only caller of
/// `rclc_polling_action_client_send_goal_raw`. Not an example: it lives under
/// `packages/testing/nros-tests/bins/`, so it resolves through
/// [`build_cmake_leaf_rmw`] rather than the `examples/`-rooted wrapper.
pub fn build_action_raw_goal_probe() -> TestResult<&'static Path> {
    ACTION_RAW_GOAL_PROBE_BINARY
        .get_or_try_init(|| {
            build_cmake_leaf_rmw(
                "packages/testing/nros-tests/bins/action-raw-goal-probe",
                "action_raw_goal_probe",
                Rmw::Zenoh,
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7385 -- the C companion listener (cached): a callback subscription
/// receiving /chatter as E2E companion frames through the C companion table,
/// with every refused frame logged by the fault callback. A test probe under
/// `packages/testing/nros-tests/bins/`, so it resolves through
/// [`build_cmake_leaf_rmw`]. Consumed by tests/safety_e2e.rs.
pub fn build_c_companion_listener() -> TestResult<&'static Path> {
    C_COMPANION_LISTENER_BINARY
        .get_or_try_init(|| {
            build_cmake_leaf_rmw(
                "packages/testing/nros-tests/bins/c-companion-listener",
                "c_companion_listener",
                Rmw::Zenoh,
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7351 -- the C companion listener over Cyclone DDS (cached), whose
/// backend refuses companion subscriptions, so the cffi layer verifies each
/// frame. Consumed by tests/safety_e2e.rs.
pub fn build_c_companion_listener_cyclonedds() -> TestResult<&'static Path> {
    C_COMPANION_LISTENER_CYCLONEDDS_BINARY
        .get_or_try_init(|| {
            build_cmake_leaf_rmw(
                "packages/testing/nros-tests/bins/c-companion-listener",
                "c_companion_listener",
                Rmw::Cyclonedds,
            )
        })
        .map(|p| p.as_path())
}

/// GitHub #7385 -- the C++ companion listener (cached), the C++ face of
/// [`build_c_companion_listener`]. Consumed by tests/safety_e2e.rs.
pub fn build_cpp_companion_listener() -> TestResult<&'static Path> {
    CPP_COMPANION_LISTENER_BINARY
        .get_or_try_init(|| {
            build_cmake_leaf_rmw(
                "packages/testing/nros-tests/bins/cpp-companion-listener",
                "cpp_companion_listener",
                Rmw::Zenoh,
            )
        })
        .map(|p| p.as_path())
}

/// Build c-action-client example (cached)
pub fn build_c_action_client() -> TestResult<&'static Path> {
    C_ACTION_CLIENT_BINARY
        .get_or_try_init(|| linux_pair_image("c", "action-client", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the c-service-server binary path
#[rstest::fixture]
pub fn c_service_server_binary() -> PathBuf {
    build_c_service_server()
        .require("c-service-server")
        .to_path_buf()
}

/// rstest fixture that provides the c-service-client binary path
#[rstest::fixture]
pub fn c_service_client_binary() -> PathBuf {
    build_c_service_client()
        .require("c-service-client")
        .to_path_buf()
}

/// rstest fixture that provides the c-service-client-callback binary path
#[rstest::fixture]
pub fn c_service_client_callback_binary() -> PathBuf {
    build_c_service_client_callback()
        .require("c-service-client-callback")
        .to_path_buf()
}

/// rstest fixture that provides the c-action-server binary path
#[rstest::fixture]
pub fn c_action_server_binary() -> PathBuf {
    build_c_action_server()
        .require("c-action-server")
        .to_path_buf()
}

/// rstest fixture that provides the c-action-client binary path
#[rstest::fixture]
pub fn c_action_client_binary() -> PathBuf {
    build_c_action_client()
        .require("c-action-client")
        .to_path_buf()
}

// ═══════════════════════════════════════════════════════════════════════════
// C XRCE Example Builders (CMake-based, XRCE-DDS backend)
// ═══════════════════════════════════════════════════════════════════════════

/// Build c-xrce-talker example (cached)
pub fn build_c_xrce_talker() -> TestResult<&'static Path> {
    C_XRCE_TALKER_BINARY
        .get_or_try_init(|| build_example_cmake_rmw("linux/c/talker", "c_talker", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// Build c-xrce-listener example (cached)
pub fn build_c_xrce_listener() -> TestResult<&'static Path> {
    C_XRCE_LISTENER_BINARY
        .get_or_try_init(|| linux_pair_image("c", "listener", Rmw::Xrce))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the c-xrce-talker binary path
#[rstest::fixture]
pub fn c_xrce_talker_binary() -> PathBuf {
    build_c_xrce_talker().require("c-xrce-talker").to_path_buf()
}

/// rstest fixture that provides the c-xrce-listener binary path
#[rstest::fixture]
pub fn c_xrce_listener_binary() -> PathBuf {
    build_c_xrce_listener()
        .require("c-xrce-listener")
        .to_path_buf()
}

// ═══════════════════════════════════════════════════════════════════════════
// RTIC QEMU Example Builders (MPS2-AN385, Cortex-M3)
// ═══════════════════════════════════════════════════════════════════════════

/// phase-535 W6 (RFC-0122 D2) — a bare-metal image on the RTIC entry
/// framework: the `Config::Rtic` cell's role, built from the Rust workspace's
/// bringup for the role's workload (`baremetal_<role>_rtic`).
fn qemu_baremetal_rtic_image(
    role: crate::fixtures::workspace_image::PairRole,
) -> TestResult<PathBuf> {
    use crate::matrix::{Config, Lang, PlatformId, Rmw};
    crate::fixtures::workspace_image::resolve_configured(
        PlatformId::QemuBaremetal,
        Lang::Rust,
        Rmw::Zenoh,
        role,
        &[Config::Rtic],
    )
}

/// Cached path to the qemu-rtic-talker binary
static QEMU_RTIC_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-rtic-listener binary
static QEMU_RTIC_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Build qemu-rtic-talker (cached)
pub fn build_qemu_rtic_talker() -> TestResult<&'static Path> {
    QEMU_RTIC_TALKER_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_rtic_image(crate::fixtures::workspace_image::PairRole::Talker)
        })
        .map(|p| p.as_path())
}

/// Build qemu-rtic-listener (cached)
pub fn build_qemu_rtic_listener() -> TestResult<&'static Path> {
    QEMU_RTIC_LISTENER_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_rtic_image(crate::fixtures::workspace_image::PairRole::Listener)
        })
        .map(|p| p.as_path())
}

/// Cached path to the RTIC levels image.
static QEMU_RTIC_LEVELS_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// phase-562 W10 -- the Rust workspace's `baremetal_levels_rtic` image (cached):
/// two derived levels, each an RTIC software task.
pub fn build_qemu_rtic_levels() -> TestResult<&'static Path> {
    QEMU_RTIC_LEVELS_BINARY
        .get_or_try_init(|| {
            build_workspace_rust_cross_entry(
                "workspace-rust-baremetal-levels-rtic",
                "thumbv7m-none-eabi",
                "baremetal_levels_rtic_entry",
            )
        })
        .map(|p| p.as_path())
}

/// Cached path to the qemu-rtic-service-server binary
static QEMU_RTIC_SERVICE_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-rtic-service-client binary
static QEMU_RTIC_SERVICE_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Build qemu-rtic-service-server (cached)
pub fn build_qemu_rtic_service_server() -> TestResult<&'static Path> {
    QEMU_RTIC_SERVICE_SERVER_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_rtic_image(crate::fixtures::workspace_image::PairRole::ServiceServer)
        })
        .map(|p| p.as_path())
}

/// Build qemu-rtic-service-client (cached)
pub fn build_qemu_rtic_service_client() -> TestResult<&'static Path> {
    QEMU_RTIC_SERVICE_CLIENT_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_rtic_image(crate::fixtures::workspace_image::PairRole::ServiceClient)
        })
        .map(|p| p.as_path())
}

// ═══════════════════════════════════════════════════════════════════════════
// C++ Example Builders (CMake-based)
// ═══════════════════════════════════════════════════════════════════════════

/// Cached path to the cpp-talker binary
static CPP_TALKER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-listener binary
static CPP_LISTENER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-service-server binary
static CPP_SERVICE_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-service-client binary
static CPP_SERVICE_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-service-client-callback binary (RFC-0041 / Phase 239)
static CPP_SERVICE_CLIENT_CALLBACK_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-action-server binary
static CPP_ACTION_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-action-client binary
static CPP_ACTION_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-action-client-callback binary (RFC-0041 / Phase 239)
static CPP_ACTION_CLIENT_CALLBACK_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the cpp-parameters binary
static CPP_PARAMETERS_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Build cpp-talker example (cached)
pub fn build_cpp_talker() -> TestResult<&'static Path> {
    CPP_TALKER_BINARY
        .get_or_try_init(|| build_example_cmake_rmw("linux/cpp/talker", "cpp_talker", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build cpp-listener example (cached)
pub fn build_cpp_listener() -> TestResult<&'static Path> {
    CPP_LISTENER_BINARY
        .get_or_try_init(|| linux_pair_image("cpp", "listener", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build cpp-service-server example (cached)
pub fn build_cpp_service_server() -> TestResult<&'static Path> {
    CPP_SERVICE_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("cpp", "service-server", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build cpp-service-client example (cached)
pub fn build_cpp_service_client() -> TestResult<&'static Path> {
    CPP_SERVICE_CLIENT_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("linux/cpp/service-client", "cpp_service_client", Rmw::Zenoh)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the cpp-talker binary path
#[rstest::fixture]
pub fn cpp_talker_binary() -> PathBuf {
    build_cpp_talker().require("cpp-talker").to_path_buf()
}

/// rstest fixture that provides the cpp-listener binary path
#[rstest::fixture]
pub fn cpp_listener_binary() -> PathBuf {
    build_cpp_listener().require("cpp-listener").to_path_buf()
}

/// Build cpp-service-client-callback example (cached, RFC-0041 / Phase 239)
pub fn build_cpp_service_client_callback() -> TestResult<&'static Path> {
    CPP_SERVICE_CLIENT_CALLBACK_BINARY
        .get_or_try_init(|| linux_pair_image("cpp", "service-client-callback", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the cpp-service-server binary path
#[rstest::fixture]
pub fn cpp_service_server_binary() -> PathBuf {
    build_cpp_service_server()
        .require("cpp-service-server")
        .to_path_buf()
}

/// rstest fixture that provides the cpp-service-client binary path
#[rstest::fixture]
pub fn cpp_service_client_binary() -> PathBuf {
    build_cpp_service_client()
        .require("cpp-service-client")
        .to_path_buf()
}

/// Build cpp-action-server example (cached)
pub fn build_cpp_action_server() -> TestResult<&'static Path> {
    CPP_ACTION_SERVER_BINARY
        .get_or_try_init(|| linux_pair_image("cpp", "action-server", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// Build cpp-action-client example (cached)
pub fn build_cpp_action_client() -> TestResult<&'static Path> {
    CPP_ACTION_CLIENT_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("linux/cpp/action-client", "cpp_action_client", Rmw::Zenoh)
        })
        .map(|p| p.as_path())
}

/// Build cpp-action-client-callback example (cached, RFC-0041 / Phase 239)
pub fn build_cpp_action_client_callback() -> TestResult<&'static Path> {
    CPP_ACTION_CLIENT_CALLBACK_BINARY
        .get_or_try_init(|| linux_pair_image("cpp", "action-client-callback", Rmw::Zenoh))
        .map(|p| p.as_path())
}

/// rstest fixture that provides the cpp-action-server binary path
#[rstest::fixture]
pub fn cpp_action_server_binary() -> PathBuf {
    build_cpp_action_server()
        .require("cpp-action-server")
        .to_path_buf()
}

/// rstest fixture that provides the cpp-action-client binary path
#[rstest::fixture]
pub fn cpp_action_client_binary() -> PathBuf {
    build_cpp_action_client()
        .require("cpp-action-client")
        .to_path_buf()
}

/// Build cpp-parameters example (cached)
pub fn build_cpp_parameters() -> TestResult<&'static Path> {
    CPP_PARAMETERS_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("linux/cpp/parameters", "cpp_parameters", Rmw::Zenoh)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the cpp-parameters binary path
#[rstest::fixture]
pub fn cpp_parameters_binary() -> PathBuf {
    build_cpp_parameters()
        .require("cpp-parameters")
        .to_path_buf()
}

/// Build c-parameters example (cached) — phase-277 W5, the C sibling of
/// cpp-parameters (extracted from the pre-W5 linux/c/talker demo block).
pub fn build_c_parameters() -> TestResult<&'static Path> {
    static C_PARAMETERS_BINARY: OnceCell<PathBuf> = OnceCell::new();
    C_PARAMETERS_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("linux/c/parameters", "c_parameters", Rmw::Zenoh)
        })
        .map(|p| p.as_path())
}

/// rstest fixture that provides the c-parameters binary path
#[rstest::fixture]
pub fn c_parameters_binary() -> PathBuf {
    build_c_parameters().require("c-parameters").to_path_buf()
}

/// Issue 2304 — the c-parameters example built on Cyclone (row
/// `c-parameters-cyclonedds`). Same source as [`build_c_parameters`]; only the
/// RMW differs, which is the whole point: the zenoh build passed while this one
/// exited 1, because nothing on the cmake road generated the `rcl_interfaces`
/// descriptors the parameter services and `/parameter_events` need.
pub fn build_c_parameters_cyclonedds() -> TestResult<&'static Path> {
    static C_PARAMETERS_CYCLONEDDS_BINARY: OnceCell<PathBuf> = OnceCell::new();
    C_PARAMETERS_CYCLONEDDS_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("linux/c/parameters", "c_parameters", Rmw::Cyclonedds)
        })
        .map(|p| p.as_path())
}

/// Issue 2828 — the C lifecycle example (row `c-lifecycle-node`): one node
/// bound with `rclc_executor_node_init` and the REP-2002 services registered
/// on it, driven by stock `ros2 lifecycle`.
pub fn build_c_lifecycle_node() -> TestResult<&'static Path> {
    static C_LIFECYCLE_NODE_BINARY: OnceCell<PathBuf> = OnceCell::new();
    C_LIFECYCLE_NODE_BINARY
        .get_or_try_init(|| {
            build_example_cmake_rmw("linux/c/lifecycle-node", "c_lifecycle_node", Rmw::Zenoh)
        })
        .map(|p| p.as_path())
}

/// phase-554 W9 -- two managed C nodes in one image, each with its own
/// lifecycle and a publisher that is silent until active. Rows
/// `c-lifecycle-pair` (zenoh), `c-lifecycle-pair-xrce` and
/// `c-lifecycle-pair-cyclonedds`.
pub fn build_c_lifecycle_pair(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH: OnceCell<PathBuf> = OnceCell::new();
    static XRCE: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONEDDS: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH,
        Rmw::Xrce => &XRCE,
        Rmw::Cyclonedds => &CYCLONEDDS,
    };
    cell.get_or_try_init(|| {
        build_example_cmake_rmw("linux/c/lifecycle-pair", "c_lifecycle_pair", rmw)
    })
    .map(|p| p.as_path())
}

/// phase-554 W9 -- the C++ twin of [`build_c_lifecycle_pair`]: two
/// `rclcpp_lifecycle::LifecycleNode`s. Rows `cpp-lifecycle-pair` (zenoh),
/// `cpp-lifecycle-pair-xrce` and `cpp-lifecycle-pair-cyclonedds`.
pub fn build_cpp_lifecycle_pair(rmw: Rmw) -> TestResult<&'static Path> {
    static ZENOH: OnceCell<PathBuf> = OnceCell::new();
    static XRCE: OnceCell<PathBuf> = OnceCell::new();
    static CYCLONEDDS: OnceCell<PathBuf> = OnceCell::new();
    let cell = match rmw {
        Rmw::Zenoh => &ZENOH,
        Rmw::Xrce => &XRCE,
        Rmw::Cyclonedds => &CYCLONEDDS,
    };
    cell.get_or_try_init(|| {
        build_example_cmake_rmw("linux/cpp/lifecycle-pair", "cpp_lifecycle_pair", rmw)
    })
    .map(|p| p.as_path())
}

/// Cached path to the qemu-rtic-action-server binary
static QEMU_RTIC_ACTION_SERVER_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Cached path to the qemu-rtic-action-client binary
static QEMU_RTIC_ACTION_CLIENT_BINARY: OnceCell<PathBuf> = OnceCell::new();

/// Build qemu-rtic-action-server (cached)
pub fn build_qemu_rtic_action_server() -> TestResult<&'static Path> {
    QEMU_RTIC_ACTION_SERVER_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_rtic_image(crate::fixtures::workspace_image::PairRole::ActionServer)
        })
        .map(|p| p.as_path())
}

/// Build qemu-rtic-action-client (cached)
pub fn build_qemu_rtic_action_client() -> TestResult<&'static Path> {
    QEMU_RTIC_ACTION_CLIENT_BINARY
        .get_or_try_init(|| {
            qemu_baremetal_rtic_image(crate::fixtures::workspace_image::PairRole::ActionClient)
        })
        .map(|p| p.as_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub #7668 -- a stale row's verdict names the command that rebuilds
    /// THAT row (its own platform and language), not the linux recipe, which
    /// builds no threadx, nuttx, freertos or baremetal row.
    #[test]
    fn a_stale_row_names_its_own_rebuild_command() {
        let row = crate::fixtures::lane::manifest_rows()
            .iter()
            .find(|r| r.kind == "workspace_fixture" && r.coord.0 == "threadx-linux")
            .expect("the manifest declares a threadx-linux workspace row");
        let msg = stale_workspace_row(&row.id, Path::new("/stamp")).to_string();
        let want = format!(
            "scripts/build/workspace-fixtures-build.sh threadx-linux {} --id {}",
            row.coord.1, row.id
        );
        assert!(msg.contains(&want), "{msg}");
        assert!(
            !msg.contains("just linux build-workspace-fixtures"),
            "{msg}"
        );
    }

    /// Issue 2707 -- both CMake spellings of the `RERUN_CMAKE` edge are found,
    /// and an edge that only NAMES `build.ninja` as an input is not.
    #[test]
    fn the_rerun_cmake_edge_is_found_in_both_cmake_spellings() {
        let cmake3 = "build build.ninja: RERUN_CMAKE | /r/cmake/A.cmake";
        let cmake4 = "build build.ninja /b/cmake_install.cmake /b/zephyr/cmake_install.cmake: \
                      RERUN_CMAKE | /r/cmake/A.cmake";
        assert!(is_build_ninja_edge(cmake3));
        assert!(is_build_ninja_edge(cmake4));
        assert!(!is_build_ninja_edge("build all: phony build.ninja"));
        assert!(!is_build_ninja_edge("build CMakeFiles/x.o: CC build.ninja"));
        assert!(!is_build_ninja_edge("rule RERUN_CMAKE"));
    }

    /// Issue 2707 -- `ninja_configure_deps` reads the inputs off a CMake 4.x
    /// edge: the shape whose miss left every Zephyr image's configure inputs
    /// unwatched.
    #[test]
    fn configure_deps_are_read_off_a_cmake_4_edge() {
        let build = crate::project_root()
            .join("tmp")
            .join(format!("rerun-cmake-edge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&build);
        fs::create_dir_all(&build).unwrap();
        let input = crate::project_root().join("cmake/NanoRosCodegenCore.cmake");
        assert!(input.is_file(), "{} vanished", input.display());
        fs::write(
            build.join("build.ninja"),
            format!(
                "rule RERUN_CMAKE\n  command = cmake\n\
                 build build.ninja {b}/cmake_install.cmake: RERUN_CMAKE | $\n    {i}\n",
                b = build.display(),
                i = input.display()
            ),
        )
        .unwrap();
        let deps = ninja_configure_deps(&build);
        let _ = fs::remove_dir_all(&build);
        assert_eq!(deps, vec![input]);
    }

    /// Issue 1684 — the shared-group lane check, both arms, with synthetic
    /// coordinates (no env, no `OnceLock`). A lane with no coordinate on the
    /// group's platform DESELECTS (`[SKIPPED:lane]`); a lane that selects it
    /// returns `Ok` so the presence/freshness check that follows still fails
    /// hard on an absent binary — the negative control, without which "skip
    /// everything" would pass the first arm.
    /// Issue 1874 -- a lane that selects the platform at ONE coordinate (tier 2:
    /// `baremetal,c,zenoh`) skips a shared-dir binary whose own row sits at
    /// another (`qemu-rs-test`, a Rust row), and still sends an in-lane row's
    /// binary to the hard presence check: the same binary, under a lane that
    /// selects its row's coordinate. Before, both fell through and the Rust one
    /// failed as "MISSING for an in-lane coordinate" because the build had,
    /// correctly, not built it. (The in-lane arm was the C talker's binary until
    /// phase-553 W5 moved that example to the CMake road and out of this group.)
    #[test]
    fn a_shared_group_binary_skips_by_its_own_rows_coordinate() {
        use std::collections::BTreeSet;
        let tier2: BTreeSet<_> = [(
            "baremetal".to_string(),
            "c".to_string(),
            "zenoh".to_string(),
        )]
        .into_iter()
        .collect();
        assert_eq!(
            crate::fixtures::lane::rows_producing_binary("baremetal", "qemu-rs-test").len(),
            1,
            "the binary name attributes to exactly one row"
        );
        let out = std::panic::catch_unwind(|| {
            shared_group_lane_check("baremetal", "qemu-rs-test", Some(&tier2))
        });
        let msg = match out {
            Err(p) => p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
            Ok(r) => panic!("an out-of-lane ROW must skip, got {r:?}"),
        };
        assert_eq!(crate::skip_marker::class_in(&msg), Some("lane"), "{msg}");
        let rust_lane: BTreeSet<_> = [(
            "baremetal".to_string(),
            "rust".to_string(),
            "zenoh".to_string(),
        )]
        .into_iter()
        .collect();
        assert!(
            shared_group_lane_check("baremetal", "qemu-rs-test", Some(&rust_lane)).is_ok(),
            "an in-lane row's binary still falls through to the presence check"
        );
        assert!(
            crate::fixtures::lane::rows_producing_binary("baremetal", "no-such-binary").is_empty(),
            "an unknown name attributes to nothing and so never skips"
        );
    }

    #[test]
    fn a_shared_group_skips_only_when_its_platform_is_out_of_lane() {
        use std::collections::BTreeSet;
        let c = |p: &str| (p.to_string(), "rust".to_string(), "zenoh".to_string());
        let linux_only: BTreeSet<_> = [c("linux"), c("zephyr")].into_iter().collect();
        let with_baremetal: BTreeSet<_> = [c("linux"), c("baremetal")].into_iter().collect();

        let out = std::panic::catch_unwind(|| {
            shared_group_lane_check("baremetal", "qemu-rs-lan9118", Some(&linux_only))
        });
        let msg = match out {
            Err(p) => p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
            Ok(r) => panic!("an out-of-lane platform must skip, got {r:?}"),
        };
        assert_eq!(crate::skip_marker::class_in(&msg), Some("lane"), "{msg}");
        assert!(
            !msg.contains("MISSING") && !msg.contains("not built"),
            "a deselection must never read as a missing fixture: {msg}"
        );

        assert!(
            shared_group_lane_check("baremetal", "qemu-rs-lan9118", Some(&with_baremetal)).is_ok(),
            "an IN-lane platform must fall through to the hard presence check"
        );
        assert!(
            shared_group_lane_check("baremetal", "qemu-rs-lan9118", None).is_ok(),
            "an un-narrowed run never skips"
        );
        assert!(
            shared_group_lane_check("no-such-platform", "x", Some(&linux_only)).is_err(),
            "an unknown group token is an error, not a silent skip"
        );
    }

    /// Issue 0608 — a group-built row must be looked up at its PLATFORM's
    /// profile, not the ambient one. The NuttX carve-out is the case that
    /// failed: the builder wrote `nros-minsizerel` and the resolver asked for
    /// `nros-relwithdebinfo`, so a binary that existed reported as MISSING.
    ///
    /// Asserts the AGREEMENT (what `platform_profile` says) rather than the
    /// constant, per #393 — restating `nros-minsizerel` here would keep passing
    /// if the carve-out moved.
    #[test]
    fn a_row_is_resolved_at_its_platforms_profile() {
        let ambient = cargo_target_profile_dir();

        for platform in ["nuttx", "nuttx-riscv", "freertos"] {
            let want = nros_cargo_profile::target_dir(
                nros_cargo_profile::platform_profile(platform)
                    .unwrap_or_else(|| panic!("{platform} lost its carve-out")),
            );
            let row = crate::fixtures::groups::GroupRow::for_test(platform);
            let rel = PathBuf::from(format!("armv7a-nuttx-eabihf/{ambient}/listener"));
            let got = rel_at_row_profile(&row, &rel);
            assert_eq!(
                got,
                PathBuf::from(format!("armv7a-nuttx-eabihf/{want}/listener")),
                "{platform}: the profile component must become the carve-out"
            );
        }

        // A platform with no carve-out is left exactly as it was — the rewrite
        // must not invent a redirect for the 190+ `linux` rows.
        let row = crate::fixtures::groups::GroupRow::for_test("linux");
        let rel = PathBuf::from(format!("{ambient}/talker"));
        assert_eq!(rel_at_row_profile(&row, &rel), rel);

        // Only the profile COMPONENT moves. A binary that happens to be named
        // like the ambient profile stays put.
        let row = crate::fixtures::groups::GroupRow::for_test("nuttx");
        let rel = PathBuf::from(format!("{ambient}/{ambient}"));
        let got = rel_at_row_profile(&row, &rel);
        let want = nros_cargo_profile::target_dir(nros_cargo_profile::NUTTX_RUST_PROFILE);
        assert_eq!(got, PathBuf::from(format!("{want}/{want}")));
    }

    /// The WORKSPACE chokepoint applies the same carve-out, keyed by the
    /// manifest row's platform. Nightly 43808375964: the FreeRTOS realtime
    /// row's binary was built at `nros-minsizerel` and reported MISSING under
    /// the ambient profile. Uses the real row, so a manifest that moved the
    /// row's platform, or a carve-out that moved, both reach this.
    #[test]
    fn a_workspace_row_is_resolved_at_its_platforms_profile() {
        let ambient = cargo_target_profile_dir();
        let row = crate::fixtures::lane::attribute_workspace_id("workspace-rust-freertos-realtime")
            .expect("the FreeRTOS realtime workspace row");
        assert_eq!(row.coord.0, "freertos");
        let want = nros_cargo_profile::target_dir(
            nros_cargo_profile::platform_profile("freertos").expect("freertos lost its carve-out"),
        );
        let rel = PathBuf::from(format!(
            "examples/workspaces/realtime-rust/target-fixtures/freertos/thumbv7m-none-eabi/{ambient}/freertos_realtime_entry"
        ));
        assert_eq!(
            path_at_platform_profile(&row.coord.0, &rel),
            PathBuf::from(format!(
                "examples/workspaces/realtime-rust/target-fixtures/freertos/thumbv7m-none-eabi/{want}/freertos_realtime_entry"
            )),
        );
        // And the chokepoint calls it (the 0608 test below's point, one funnel over).
        let src = include_str!("mod.rs");
        let body = src
            .split("fn require_prebuilt_workspace_binary(")
            .nth(1)
            .and_then(|b| b.split("\nfn ").next())
            .expect("require_prebuilt_workspace_binary");
        assert!(
            body.contains("path_at_platform_profile("),
            "require_prebuilt_workspace_binary no longer applies the platform's profile"
        );
    }

    /// Issue 0608 — and the RESOLVER must actually call it.
    ///
    /// The test above passes with the chokepoint bypassed, because it exercises
    /// `rel_at_row_profile` directly. That is the gap this codebase keeps
    /// finding in gates (issue 0196): the rule is right and the wiring is not
    /// checked. So drive `require_prebuilt_row_binary` for real and assert on
    /// the path it went looking for.
    #[test]
    fn the_row_resolver_uses_the_carve_out_profile() {
        // This test drives the resolver with a FABRICATED row
        // (`GroupRow::for_test`, an artifact_root that does not exist) to read
        // back which profile the lookup asked for. Under a narrowed lane — `just
        // ci-matrix` exports `NROS_TEST_COORDS` — the resolver's coordinate skip
        // fires BEFORE it composes that path, so the assertion would read
        // `[SKIPPED:lane] out of lane: … nuttx,rust,zenoh` instead of the profile
        // dir and the test could never pass in tier 2.
        //
        // A lane skip is ABSORBING (issue 0445): whatever the call would have
        // reported is replaced by a message explaining itself. A synthetic row
        // has no manifest identity to narrow ON, so the narrowing is meaningless
        // here rather than merely inconvenient — which is why it is passed as
        // `lane: None` below.
        //
        // Issue 1313 — that used to be an `unsafe remove_var(RUN_COORDS_ENV)`,
        // on the same "nextest runs each test in its own process" grounds as the
        // `fixture_absence_class_tests` pair, and with an ordering requirement
        // its own comment spelled out: it had to run before the first
        // `lane::run_coords()` in the process, because that latches a
        // `OnceLock`. Under plain `cargo test --lib` neither holds. `None` says
        // exactly the same thing with no global state, no ordering and no write
        // that a sibling's read could race.
        let ambient = cargo_target_profile_dir();
        let want = nros_cargo_profile::target_dir(nros_cargo_profile::NUTTX_RUST_PROFILE);
        assert_ne!(
            want, ambient,
            "the carve-out must differ or this proves nothing"
        );

        // `shared: false` routes `row_resolved_dir` through `artifact_root`,
        // repo-relative — so point it at a directory that does not exist and
        // read which profile the lookup asked for.
        let mut row = crate::fixtures::groups::GroupRow::for_test("nuttx");
        row.shared = false;
        row.artifact_root = "tmp/issue-0608-probe".to_string();

        let rel = PathBuf::from(format!("armv7a-nuttx-eabihf/{ambient}/listener"));

        // `catch_unwind`, not `expect_err`: a missing IN-LANE fixture is a
        // "broken promise" PANIC, not an `Err` — a gated run already asserted
        // the lane was built. Either way the diagnostic names the path it went
        // looking for, which is what this test reads. `gate_promised: true`
        // picks the panic arm DELIBERATELY rather than inheriting whichever arm
        // the host's environment happens to select (issue 1313), so the branch
        // this test takes is the same one in every invocation.
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let outcome = std::panic::catch_unwind(|| {
            require_prebuilt_row_binary_in(
                &row,
                &rel,
                None,
                AbsenceEnv {
                    gate_promised: true,
                },
            )
        });
        std::panic::set_hook(prev);

        let msg = match outcome {
            Err(payload) => payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "<non-string panic>".to_string()),
            Ok(Err(e)) => format!("{e:?}"),
            Ok(Ok(p)) => panic!("no such fixture exists, yet it resolved: {}", p.display()),
        };

        assert!(
            msg.contains(&format!("armv7a-nuttx-eabihf/{want}/listener")),
            "resolver looked somewhere other than the carve-out profile: {msg}"
        );
        assert!(
            !msg.contains(&format!("armv7a-nuttx-eabihf/{ambient}/listener")),
            "resolver still used the AMBIENT profile — this is issue 0608: {msg}"
        );
    }

    /// phase-363 — the bootstrap fallback must be VISIBLE.
    ///
    /// Measured: every zenoh fixture build dir carries a build-script record, so
    /// this arm is unreachable today. That is the argument for the assertion,
    /// not against it — an arm that never runs is one nobody notices has
    /// started running, and CLAUDE.md tells the reader to believe the `probe:`
    /// line over the verdict.
    #[test]
    fn falling_back_to_a_hand_authored_input_set_is_reported() {
        staleness::begin_probe();
        assert!(
            !staleness::probe_accounting().contains("UNMEASURED"),
            "a measured probe must not claim otherwise"
        );

        staleness::note_unmeasured_input_set();
        assert!(
            staleness::probe_accounting().contains("UNMEASURED"),
            "the fallback must say so in the line the reader is told to trust"
        );

        // …and the next probe starts clean, or one degraded resolution would
        // taint every later verdict in the process.
        staleness::begin_probe();
        assert!(!staleness::probe_accounting().contains("UNMEASURED"));
    }

    /// phase-363 — the zpico probe reads the inputs cargo RECORDED, not a
    /// hand-authored walk. Hermetic: builds a fake build-script `output` in a
    /// temp tree, so it asserts the parser and the search, never a real fixture.
    /// Issue 0696 — a RELATIVE `rerun-if-changed` entry belongs to the crate that
    /// recorded it, never to whatever directory the test process happens to run in.
    ///
    /// `zpico-sys` records `rerun-if-changed=src/lib.rs` (its own). A nextest
    /// binary's CWD is `packages/testing/nros-tests`, so resolving that entry
    /// against the CWD produced the HARNESS's `src/lib.rs` — a file no C fixture
    /// depends on, in-repo enough to pass the filter, and unclearable by any
    /// build. This pins the base rather than the symptom: both paths exist, so a
    /// regression cannot hide behind a missing file.
    #[test]
    fn relative_recorded_input_resolves_against_the_recording_crate() {
        let harness_lib = project_root().join("packages/testing/nros-tests/src/lib.rs");
        let zpico_lib = zpico_manifest_dir().join("src/lib.rs");
        assert!(
            harness_lib.is_file() && zpico_lib.is_file(),
            "both files must exist or this test proves nothing"
        );

        let resolved = zpico_manifest_dir()
            .join("src/lib.rs")
            .canonicalize()
            .unwrap();
        assert_eq!(
            resolved,
            zpico_lib.canonicalize().unwrap(),
            "a relative entry must land in zpico-sys"
        );
        assert_ne!(
            resolved,
            harness_lib.canonicalize().unwrap(),
            "issue 0696: `src/lib.rs` resolved into the test harness, so every \
             native C/C++ fixture read STALE against a file it never depended on"
        );
    }

    #[test]
    fn zpico_inputs_come_from_the_build_script_output() {
        let root = project_root();
        let tmp = root.join("tmp/zpico-probe-test");
        let _ = fs::remove_dir_all(&tmp);
        // The REAL nesting corrosion produces, measured on
        // `examples/rv-virt-threadx/cpp/action-client/build-zenoh`:
        //   cargo/<pkg>_<hash>/<triple>/<profile>/build/zpico-sys-<hash>/output
        // The `zpico-sys-*` dir is matched at recursion depth 5 from the build
        // dir — measured, not counted by eye: MAX_DEPTH 4 fails this test and 5
        // passes. The shipped 8 is that bound plus headroom for a deeper
        // corrosion layout, and it is a real bound rather than a round number:
        // without it a staleness probe walks the whole cmake tree.
        let bs = tmp.join(
            "cargo/nano-ros_0b88c/riscv64gc-unknown-none-elf/release/build/zpico-sys-deadbeef",
        );
        fs::create_dir_all(&bs).unwrap();

        // A real in-repo path, a real in-repo DIR, and two that must be dropped:
        // a system header (not in-repo) and a non-rerun line.
        let in_repo_file = root.join("packages/rmw/zenoh/zpico-sys/c/zpico/zpico.c");
        let in_repo_dir = root.join("packages/platform/nros-platform-api/include");
        fs::write(
            bs.join("output"),
            format!(
                "cargo:rerun-if-changed={}\n\
                 cargo:rerun-if-changed={}\n\
                 cargo:rerun-if-changed=/usr/include/stdio.h\n\
                 cargo:rustc-link-lib=static=zpico\n",
                in_repo_file.display(),
                in_repo_dir.display(),
            ),
        )
        .unwrap();

        let found = zpico_recorded_inputs(&tmp);
        assert!(
            found.contains(&in_repo_file.canonicalize().unwrap()),
            "the recorded C source must be an input: {found:?}"
        );
        assert!(
            found.contains(&in_repo_dir.canonicalize().unwrap()),
            "a recorded DIRECTORY must be an input — this is the entry the old \
             walk could not see: {found:?}"
        );
        assert!(
            !found.iter().any(|p| p.starts_with("/usr")),
            "a system header is not this tree's staleness: {found:?}"
        );

        // The measured set must be BROADER than the old walk: prove the
        // directory entry lies outside `zpico-sys/c`, which is all the walk
        // ever looked at.
        let old_walk_root = root.join("packages/rmw/zenoh/zpico-sys/c");
        assert!(
            !in_repo_dir.starts_with(&old_walk_root),
            "this assertion is vacuous if the include tree moved under the walk"
        );

        // A DIRECTORY input reports a newer file inside it — the case the
        // extension-filtered walk also could not express.
        let long_ago = std::time::SystemTime::UNIX_EPOCH;
        assert!(
            newest_path_after(&in_repo_dir, long_ago).is_some(),
            "a directory input must resolve to a file under it"
        );
        // …and nothing is newer than the far future, so this is not a probe
        // that simply always fires.
        let far_future = std::time::SystemTime::now() + std::time::Duration::from_secs(86_400);
        assert!(
            newest_path_after(&in_repo_dir, far_future).is_none(),
            "the probe must not report staleness against a future binary"
        );

        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn test_project_root_has_examples() {
        let root = project_root();
        assert!(root.join("examples").exists());
    }

    /// A staleness verdict must carry what the probe compared and how long the
    /// coordinate has not run (issue 0445) — otherwise it absorbs the runtime
    /// result nobody then sees, which is how issue 0444 hid behind 0442.
    #[test]
    fn a_stale_verdict_reports_its_own_reasoning_and_its_age() {
        // Unique per invocation: phase-353 W2 gave the probe on-disk memory
        // (`.nros-srcbaseline`, written beside the artifact), so a FIXED
        // directory is shared mutable state between parallel tests in this
        // binary. The path was safe only while the probe was stateless.
        let dir = project_root().join(format!(
            "target/nros-probe-selftest-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("fixture-bin");
        let src = dir.join("edited.rs");
        // Binary first, then the source, so the source is unambiguously newer.
        fs::write(&bin, b"binary").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&src, b"edit").unwrap();
        // Two deps: one exempt (regenerated in place), one real edit.
        let exempt = project_root().join("packages/rmw/zenoh/zpico-sys/c/include/zpico.h");
        fs::write(
            bin.with_extension("d"),
            format!(
                "{}: {} {}\n",
                bin.display(),
                exempt.display(),
                src.display()
            ),
        )
        .unwrap();

        staleness::record_fresh(&bin).expect("self-test probe is not degraded");
        let first = probe_prebuilt_binary_fresh(&bin).unwrap_err().to_string();
        assert!(
            first.contains("probe:") && first.contains("examined 2"),
            "the verdict must account for what it compared: {first}"
        );
        assert!(
            first.contains("exempted 1 regenerated-in-place header"),
            "an exemption applied by one arm and not its sibling IS issue 0442, and \
             it is only visible if the verdict prints it: {first}"
        );
        assert!(
            !first.contains("NOT RUN"),
            "one stale verdict is the normal case: {first}"
        );

        let _ = probe_prebuilt_binary_fresh(&bin);
        let third = probe_prebuilt_binary_fresh(&bin).unwrap_err().to_string();
        assert!(
            third.contains("NOT RUN") && third.contains("3th consecutive"),
            "a coordinate stale run after run has produced no runtime result and \
             must say so: {third}"
        );

        // Resolving fresh ends the non-running run.
        fs::remove_file(bin.with_extension("d")).unwrap();
        probe_prebuilt_binary_fresh(&bin).unwrap();
        fs::write(
            bin.with_extension("d"),
            format!("{}: {}\n", bin.display(), src.display()),
        )
        .unwrap();
        let after = probe_prebuilt_binary_fresh(&bin).unwrap_err().to_string();
        assert!(
            !after.contains("NOT RUN"),
            "the count measures non-running, not age — a cell that ran must reset: {after}"
        );

        staleness::record_fresh(&bin).expect("self-test probe is not degraded");
        let _ = fs::remove_dir_all(&dir);
    }
    /// phase-353 W2 direction (3) — the DEP-INFO arm must be content-aware too.
    ///
    /// The zephyr arm has consulted `candidates_changed_content_policy` since #147 /
    /// phase-286 W2; this arm compared raw mtimes, so `git pull --rebase`,
    /// `git stash push/pop` and a branch switch — all of which rewrite tracked
    /// files whose BYTES are identical — turned every prebuilt fixture cold
    /// (~28 s per cold Zephyr leaf, issue 0509 / issue 0466). One probe, two
    /// arms, one of them wrong: issue 0442's shape.
    ///
    /// The test drives `dep_info_newer_source` through a real `.d` file, so it
    /// fails if the arm stops consulting the shared helper.
    #[test]
    fn dep_info_arm_forgives_a_byte_identical_rewrite_but_not_an_edit() {
        use std::{thread::sleep, time::Duration};
        let dir = std::env::temp_dir().join(format!("nros-w2-depinfo-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bin = dir.join("fixture");
        let src = dir.join("watched.rs");
        fs::write(&src, b"fn main() {}").unwrap();
        fs::write(&bin, b"ARTIFACT").unwrap();
        // rustc's dep-info shape: `<target>: <deps>`
        fs::write(
            bin.with_extension("d"),
            format!("{}: {}\n", bin.display(), src.display()),
        )
        .unwrap();

        // Baseline: nothing newer than the binary.
        assert!(
            dep_info_newer_source(&bin).is_none(),
            "a freshly built fixture must not be stale"
        );

        // The rewrite a rebase performs: same bytes, newer mtime.
        sleep(Duration::from_millis(10));
        fs::write(&src, b"fn main() {}").unwrap();
        assert!(
            dep_info_newer_source(&bin).is_none(),
            "an mtime-only rewrite was called STALE — the treadmill is back"
        );

        // A real edit must still be caught, or the probe is worthless.
        sleep(Duration::from_millis(10));
        fs::write(&src, b"fn main() { edited() }").unwrap();
        assert!(
            dep_info_newer_source(&bin).is_some(),
            "an edited source was forgiven — the fixture would run against stale code"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// issue 1710 — a source edit that changes no object code is answered by
    /// the build, and only when the binary provably links that build.
    ///
    /// Measured: `rustfmt` reflowed two lines of `nros-cpp/src/action.rs`,
    /// cargo rebuilt `libnros_cpp.a` byte-identical, `copy_if_different` left
    /// the linked copy alone, nothing relinked — and the source-content arm
    /// called `c_service_server` STALE forever. Hermetic: a synthetic corrosion
    /// layout with mtimes set explicitly, so this asserts the rule rather than
    /// anybody's build tree. Each negative case breaks exactly one condition.
    #[test]
    fn a_byte_identical_cargo_rebuild_the_binary_links_answers_its_inputs() {
        use std::time::{Duration, SystemTime};
        let root = project_root();
        let tmp = root.join("tmp/issue-1710-probe");
        let _ = fs::remove_dir_all(&tmp);

        let t = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
        let set_mtime = |p: &Path, when: SystemTime| {
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(when)
                .unwrap();
        };

        // cargo/<pkg>_<hash>/<triple>/<profile>/{deps/,libnros_cpp.{a,d}}, plus
        // the copy cmake links at nano_ros/packages/api/nros-cpp/libnros_cpp.a.
        let profile = tmp.join("cargo/nano-ros_1147c/x86_64-unknown-linux-gnu/release");
        fs::create_dir_all(profile.join("deps")).unwrap();
        let copy_dir = tmp.join("nano_ros/packages/api/nros-cpp");
        fs::create_dir_all(&copy_dir).unwrap();
        let src = tmp.join("src/action.rs");
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, "//! reflowed by rustfmt\n").unwrap();
        let archive = profile.join("libnros_cpp.a");
        let copy = copy_dir.join("libnros_cpp.a");
        let binary = tmp.join("c_service_server");
        fs::write(&archive, b"!<arch>\nsame bytes").unwrap();
        fs::write(&copy, b"!<arch>\nsame bytes").unwrap();
        fs::write(&binary, b"ELF").unwrap();
        let dep_file = profile.join("libnros_cpp.d");
        fs::write(
            &dep_file,
            format!("{}: {}\n", archive.display(), src.display()),
        )
        .unwrap();

        // The measured timeline: copy + link at 08:14, the edit, then cargo's
        // byte-identical rebuild at 08:40 that nothing copied or relinked.
        set_mtime(&copy, t(0));
        set_mtime(&binary, t(1));
        set_mtime(&src, t(100));
        set_mtime(&archive, t(200));
        let bin_mtime = t(1);

        assert_eq!(
            cargo_unit_link_cover(&tmp, &dep_file, bin_mtime),
            Some(1),
            "cargo rebuilt after the edit and the binary links those bytes"
        );
        let (newer, candidates) = cargo_rust_inputs(&tmp, bin_mtime);
        assert!(
            newer.is_none() && candidates.is_empty(),
            "a covered unit's inputs are answered, not compared: {newer:?} {candidates:?}"
        );

        // (2) the linked copy differs: the edit DID change the code.
        fs::write(&copy, b"!<arch>\nold bytes").unwrap();
        set_mtime(&copy, t(0));
        assert_eq!(cargo_unit_link_cover(&tmp, &dep_file, bin_mtime), None);
        assert_eq!(
            cargo_rust_inputs(&tmp, bin_mtime).0.as_deref(),
            Some(src.as_path()),
            "an uncovered unit falls back to the normal arm"
        );
        fs::write(&copy, b"!<arch>\nsame bytes").unwrap();
        set_mtime(&copy, t(0));

        // (1) the source moved after cargo's last build: cargo never saw it.
        set_mtime(&src, t(300));
        assert_eq!(cargo_unit_link_cover(&tmp, &dep_file, bin_mtime), None);
        set_mtime(&src, t(100));

        // (3) the copy moved after the link: the binary predates it.
        set_mtime(&copy, t(50));
        assert_eq!(cargo_unit_link_cover(&tmp, &dep_file, bin_mtime), None);
        set_mtime(&copy, t(0));

        // No copy at all: "not shown", never "covered".
        fs::remove_file(&copy).unwrap();
        assert_eq!(cargo_unit_link_cover(&tmp, &dep_file, bin_mtime), None);

        fs::remove_dir_all(&tmp).unwrap();
    }

    /// issue 2138 — an edit to a build-script DEPENDENCY that changes nothing
    /// the script emits is answered by the build, the zpico arm's twin of
    /// issue 1710.
    ///
    /// Measured: after a `nros-zpico-build/src/lib.rs` edit, `zpico-sys`'s
    /// build script re-ran, cargo rebuilt `libnros_cpp.a`, nothing relinked,
    /// and the recorded DIRECTORY `nros-zpico-build/src` made `rosout-talker-c`
    /// read STALE nine times running. Hermetic, mtimes set explicitly; each
    /// negative case breaks exactly one condition.
    #[test]
    fn a_build_script_rerun_the_binary_links_answers_its_recorded_inputs() {
        use std::time::{Duration, SystemTime};
        let root = project_root();
        // `zpico_c_inputs` reads only a build dir whose name says zenoh.
        let tmp = root.join("tmp/issue-2138-probe-build-zenoh");
        let _ = fs::remove_dir_all(&tmp);

        let t = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
        let set_mtime = |p: &Path, when: SystemTime| {
            fs::File::open(p).unwrap().set_modified(when).unwrap();
        };

        let profile = tmp.join("cargo/nros-cpp-image_be6e1/x86_64-unknown-linux-gnu/release");
        let script = profile.join("build/zpico-sys-6d12d708b33503b2");
        fs::create_dir_all(&script).unwrap();
        fs::create_dir_all(profile.join("deps")).unwrap();
        let copy_dir = tmp.join("nano_ros/packages/api/nros-cpp");
        fs::create_dir_all(&copy_dir).unwrap();
        // The recorded input is a DIRECTORY, as `nros-zpico-build/src` is.
        let dep_src = tmp.join("nros-zpico-build/src");
        fs::create_dir_all(&dep_src).unwrap();
        let lib_rs = dep_src.join("lib.rs");
        fs::write(&lib_rs, "// a comment the script never reads\n").unwrap();
        let output = script.join("output");
        fs::write(
            &output,
            format!("cargo:rerun-if-changed={}\n", dep_src.display()),
        )
        .unwrap();
        let archive = profile.join("libnros_cpp.a");
        let copy = copy_dir.join("libnros_cpp.a");
        let binary = tmp.join("rosout_talker_c");
        fs::write(&archive, b"!<arch>\nsame bytes").unwrap();
        fs::write(&copy, b"!<arch>\nsame bytes").unwrap();
        fs::write(&binary, b"ELF").unwrap();
        let dep_file = profile.join("libnros_cpp.d");
        fs::write(
            &dep_file,
            format!("{}: {}\n", archive.display(), lib_rs.display()),
        )
        .unwrap();

        // Link at 02:30, the edit at 04:53, then the 09:43 rebuild: the script
        // re-ran, cargo rebuilt the archive byte-identical, nothing relinked.
        set_mtime(&copy, t(0));
        set_mtime(&binary, t(1));
        set_mtime(&lib_rs, t(100));
        set_mtime(&dep_src, t(100));
        set_mtime(&output, t(200));
        set_mtime(&archive, t(250));
        set_mtime(&dep_file, t(250));
        let bin_mtime = t(1);
        let recorded = vec![dep_src.clone()];

        assert_eq!(
            zpico_recorded_link_cover(&tmp, &recorded, bin_mtime),
            Some(1),
            "the script re-ran after the edit and the binary links its result"
        );
        let (newer, candidates) = zpico_c_inputs(&binary, bin_mtime);
        assert!(
            newer.is_none() && candidates.is_empty(),
            "a covered recorded set is answered, not compared: {newer:?} {candidates:?}"
        );

        // (1) the dependency moved after the script's last run.
        set_mtime(&lib_rs, t(300));
        assert_eq!(zpico_recorded_link_cover(&tmp, &recorded, bin_mtime), None);
        assert_eq!(
            zpico_c_inputs(&binary, bin_mtime).0.as_deref(),
            Some(lib_rs.canonicalize().unwrap().as_path()),
            "an uncovered recorded set falls back to the normal arm"
        );
        set_mtime(&lib_rs, t(100));

        // (2) the archive predates the script's run: cargo never rebuilt it.
        set_mtime(&archive, t(150));
        assert_eq!(zpico_recorded_link_cover(&tmp, &recorded, bin_mtime), None);
        set_mtime(&archive, t(250));

        // (2) the linked copy differs: the rebuild DID change the code.
        fs::write(&copy, b"!<arch>\nold bytes").unwrap();
        set_mtime(&copy, t(0));
        assert_eq!(zpico_recorded_link_cover(&tmp, &recorded, bin_mtime), None);

        // No build-script output: "not shown", never "covered".
        fs::write(&copy, b"!<arch>\nsame bytes").unwrap();
        set_mtime(&copy, t(0));
        fs::remove_file(&output).unwrap();
        assert_eq!(zpico_recorded_link_cover(&tmp, &recorded, bin_mtime), None);

        fs::remove_dir_all(&tmp).unwrap();
    }

    /// issue 1005 — a build-script DEPENDENCY crate is an input of a cmake
    /// fixture, and the probe must be able to see it.
    ///
    /// `Z_TRANSPORT_LEASE_MS` lives in `nros-zpico-build`, which `zpico-sys`
    /// build-depends on. Cargo tracks that through its unit graph and never
    /// through a `rerun-if-changed` path, so the arm that replays recorded
    /// paths is blind to it BY CONSTRUCTION — measured on the FreeRTOS C
    /// talker, whose recorded set names 28 in-repo inputs and none of them
    /// there. Ten days of FreeRTOS zenoh fixtures therefore read FRESH while
    /// baking the 10 s lease issue 0906 measured at 19 heard of 77.
    ///
    /// Hermetic: a synthetic corrosion layout plus a `.d` in the shape cargo
    /// writes, so this asserts the search and the parse rather than the state
    /// of anybody's build tree.
    #[test]
    fn a_build_script_dependency_crate_is_a_staleness_input() {
        let root = project_root();
        let tmp = root.join("tmp/issue-1005-probe");
        let _ = fs::remove_dir_all(&tmp);

        // The layout corrosion produces, measured on
        // `examples/mps2-an385-freertos/c/talker/build-zenoh` (2026-09-04):
        //   cargo/<pkg>_<hash>/<triple>/<profile>/{deps/,libnros_c.d,libnros_c.a}
        let profile = tmp.join("cargo/nano-ros_0b88c/thumbv7m-none-eabi/release");
        fs::create_dir_all(profile.join("deps")).unwrap();

        // The build-script dependency crate that issue 1005 measured.
        let build_dep = root.join("packages/rmw/zenoh/nros-zpico-build/src/lib.rs");
        assert!(
            build_dep.is_file(),
            "the crate this probes moved; re-point the test, do not delete it"
        );
        fs::write(
            profile.join("libnros_c.d"),
            format!(
                "{}: {} /usr/include/stdio.h\n",
                profile.join("libnros_c.a").display(),
                build_dep.display(),
            ),
        )
        .unwrap();
        // `deps/*.d` must NOT be read: those name paths RELATIVE to the cargo
        // invocation's cwd, and a nextest process resolving one against ITS cwd
        // is issue 0696 — one wrong file, always the same one. The staticlib
        // `.d` beside the `.a` is absolute and is already their union.
        fs::write(
            profile.join("deps/nros_zpico_build-dead.d"),
            "x: src/lib.rs\n",
        )
        .unwrap();

        let long_ago = std::time::SystemTime::UNIX_EPOCH;
        let (newer, candidates) = cargo_rust_inputs(&tmp, long_ago);
        assert_eq!(
            newer.as_deref(),
            Some(build_dep.as_path()),
            "the build-script dependency must be reported: {candidates:?}"
        );
        assert!(
            !candidates
                .iter()
                .any(|p| p.ends_with("src/lib.rs") && p.is_relative()),
            "a relative `deps/*.d` entry must not enter the set (issue 0696): {candidates:?}"
        );

        // …and this is not a probe that simply always fires.
        let far_future = std::time::SystemTime::now() + std::time::Duration::from_secs(86_400);
        assert!(
            cargo_rust_inputs(&tmp, far_future).0.is_none(),
            "nothing is newer than a future artifact"
        );

        // The point of the arm: the RECORDED-path arm cannot express this. Its
        // set is what a build script READ, never what it was COMPILED FROM.
        let recorded = zpico_recorded_inputs(&tmp);
        assert!(
            !recorded.contains(&build_dep),
            "if the recorded set ever names it, this test is vacuous"
        );

        fs::remove_dir_all(&tmp).unwrap();
    }

    /// issue 1005 — …and the PROBE must actually consult that arm.
    ///
    /// The test above drives `cargo_rust_inputs` directly, so it passes with
    /// the arm unwired. That is the gap this codebase keeps finding in gates
    /// (issue 0196): the rule is right and the wiring is not checked. So drive
    /// `cmake_dep_info_newer_source` end to end over a synthetic build dir and
    /// assert it reports the cargo-side input.
    ///
    /// The synthetic input is given a FUTURE mtime and the artifact a present
    /// one, so every other arm is quiet by construction: `ninja -t deps` has no
    /// graph to answer from, and the zpico bootstrap walk sees a real
    /// `zpico-sys/c` tree that is older than the artifact. Whatever this
    /// reports therefore came from the cargo arm and nowhere else.
    #[test]
    fn the_cmake_probe_consults_the_cargo_input_arm() {
        let root = project_root();
        let tmp = root.join("tmp/issue-1005-wiring");
        let _ = fs::remove_dir_all(&tmp);
        let build_dir = tmp.join("build-zenoh");
        let profile = build_dir.join("cargo/nano-ros_0b88c/thumbv7m-none-eabi/release");
        fs::create_dir_all(profile.join("deps")).unwrap();
        // Present, but unanswerable: `ninja_dep_paths` requires the log to
        // exist and yields nothing when the query fails.
        fs::write(build_dir.join(".ninja_deps"), b"").unwrap();

        let input = tmp.join("synthetic_input.rs");
        fs::write(&input, "// issue 1005 wiring probe\n").unwrap();
        fs::write(
            profile.join("libnros_c.d"),
            format!(
                "{}: {}\n",
                profile.join("libnros_c.a").display(),
                input.display()
            ),
        )
        .unwrap();

        let binary = build_dir.join("c_talker");
        fs::write(&binary, b"\x7fELF not really\n").unwrap();
        let day = std::time::Duration::from_secs(86_400);
        fs::File::options()
            .write(true)
            .open(&input)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::now() + day))
            .unwrap();

        let verdict = cmake_dep_info_newer_source(&binary);
        assert_eq!(
            verdict.as_deref(),
            Some(input.as_path()),
            "the cmake probe must reach the cargo dep-info arm; without it the \
             fixture reports FRESH against an input cargo itself recorded"
        );

        fs::remove_dir_all(&tmp).unwrap();
    }

    /// issue 1005, second half — the build-script record lives across a SYMLINK.
    ///
    /// Since the phase-340 shared cargo group dir, a cross-compiled leaf's
    /// `build-<rmw>/cargo` is a symlink into `build/corrosion-cargo/<platform>/
    /// <hash>/`. A directory entry's `file_type()` LSTATs, so it answers "not a
    /// directory" for that symlink and the walk stopped dead: measured
    /// 2026-09-04, `zpico_recorded_inputs` returned 0 entries for every
    /// FreeRTOS / NuttX / ThreadX fixture, and the probe silently ran the
    /// hand-authored bootstrap walk that
    /// `falling_back_to_a_hand_authored_input_set_is_reported` calls
    /// unreachable. It reported 28 entries once the walk STATted instead.
    ///
    /// The fallback announces itself only through `probe_accounting()`, which
    /// is rendered inside a STALE message — so on the FRESH path, the direction
    /// that matters, it said nothing at all.
    #[test]
    fn the_build_script_record_is_found_across_a_symlinked_cargo_dir() {
        let root = project_root();
        let tmp = root.join("tmp/issue-1005-symlink");
        let _ = fs::remove_dir_all(&tmp);

        let build_dir = tmp.join("build-zenoh");
        fs::create_dir_all(&build_dir).unwrap();
        let group = tmp.join("corrosion-cargo/freertos/2e024fb928e1");
        let bs = group.join("thumbv7m-none-eabi/release/build/zpico-sys-deadbeef");
        fs::create_dir_all(&bs).unwrap();
        let in_repo_file = root.join("packages/rmw/zenoh/zpico-sys/c/zpico/zpico.c");
        fs::write(
            bs.join("output"),
            format!("cargo:rerun-if-changed={}\n", in_repo_file.display()),
        )
        .unwrap();
        std::os::unix::fs::symlink(&group, build_dir.join("cargo")).unwrap();

        let found = zpico_recorded_inputs(&build_dir);
        assert!(
            found.contains(&in_repo_file.canonicalize().unwrap()),
            "the walk must cross the group-dir symlink, or every cross-compiled \
             fixture silently falls back to the hand-authored input set: {found:?}"
        );

        fs::remove_dir_all(&tmp).unwrap();
    }

    /// issue 1954 — a SIBLING leaf's folder in the shared group dir is not an
    /// input of this binary.
    ///
    /// The layout measured on `examples/mps2-an385-freertos/cpp/talker/
    /// build-zenoh` (2026-10-20): `cargo` -> `build/corrosion-cargo/freertos/
    /// <hash>/`, holding one `nros-c-image_<hash>` / `nros-cpp-image_<hash>`
    /// folder per leaf (30), of which the talker's `build.ninja` passes two as
    /// `--target-dir`. A sibling's `.d` names that sibling's generated
    /// `src/lib.rs`; giving it a future mtime must not make this binary STALE,
    /// while the same edit in this leaf's own folder still must.
    #[test]
    fn a_sibling_leafs_image_crate_is_not_a_staleness_input() {
        let root = project_root();
        let tmp = root.join("tmp/issue-1954-sibling");
        let _ = fs::remove_dir_all(&tmp);

        let build_dir = tmp.join("talker/build-zenoh");
        fs::create_dir_all(&build_dir).unwrap();
        let group = tmp.join("corrosion-cargo/freertos/a29e5aaa6870");
        std::os::unix::fs::symlink(&group, build_dir.join("cargo")).unwrap();

        let unit = |folder: &str, input: &Path| {
            let profile = group.join(folder).join("thumbv7m-none-eabi/release");
            fs::create_dir_all(profile.join("deps")).unwrap();
            fs::write(
                profile.join("libnros_c.d"),
                format!(
                    "{}: {}\n",
                    profile.join("libnros_c.a").display(),
                    input.display()
                ),
            )
            .unwrap();
            let bs = profile.join("build/zpico-sys-deadbeef");
            fs::create_dir_all(&bs).unwrap();
            fs::write(
                bs.join("output"),
                format!("cargo:rerun-if-changed={}\n", input.display()),
            )
            .unwrap();
        };
        let own_src = tmp.join("talker/own_lib.rs");
        let sibling_src = tmp.join("service-client/sibling_lib.rs");
        fs::create_dir_all(sibling_src.parent().unwrap()).unwrap();
        fs::write(&own_src, "// own\n").unwrap();
        fs::write(&sibling_src, "// sibling\n").unwrap();
        unit("nros-c-image_ce006", &own_src);
        unit("nros-c-image_b74e9", &sibling_src);

        // Before the build manifest exists the scope is unknown, and the walk
        // admits everything: over-broad, i.e. toward STALE.
        let before = cargo_rust_inputs(&build_dir, std::time::SystemTime::UNIX_EPOCH).1;
        assert!(before.contains(&sibling_src), "{before:?}");

        fs::write(
            build_dir.join("build.ninja"),
            format!(
                "  COMMAND = cargo build --target-dir {}/cargo/nros-c-image_ce006 \
                 && cargo build --target-dir {}/nano_ros_cpp_ffi_x/target\n",
                build_dir.display(),
                build_dir.display()
            ),
        )
        .unwrap();

        let now = std::time::SystemTime::now();
        let future = now + std::time::Duration::from_secs(86_400);
        let set_mtime = |p: &Path, t| {
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(t))
                .unwrap()
        };

        set_mtime(&sibling_src, future);
        let (newer, candidates) = cargo_rust_inputs(&build_dir, now);
        assert_eq!(
            newer, None,
            "a sibling's generated image crate made this binary STALE: {candidates:?}"
        );
        assert!(candidates.contains(&own_src), "{candidates:?}");
        assert!(!candidates.contains(&sibling_src), "{candidates:?}");
        // The build-script record is scoped by the same rule. Both recorded
        // paths are outside the repo, so compare via the walk directly.
        let scope = CargoScope::of(&build_dir);
        let outputs = find_build_script_outputs(&build_dir, "zpico-sys-", &scope, 0);
        assert_eq!(outputs.len(), 1, "{outputs:?}");
        assert!(
            outputs[0].to_string_lossy().contains("nros-c-image_ce006"),
            "{outputs:?}"
        );

        // …and this is not a probe that went blind: the leaf's OWN edit is seen.
        set_mtime(&own_src, future);
        assert_eq!(
            cargo_rust_inputs(&build_dir, now).0.as_deref(),
            Some(own_src.as_path())
        );

        fs::remove_dir_all(&tmp).unwrap();
    }
    /// issue 1045 — the leaf-`target/` literals still in this file are correct
    /// only because their platforms have no profile CARVE-OUT.
    ///
    /// Issue 1027 fixed the NuttX and FreeRTOS locators, which spelled a leaf
    /// `target/<triple>/<profile>/` path and got the profile wrong: the artifact
    /// root redirect in `require_prebuilt_binary` had already worked, and only
    /// the profile component was stale. FreeRTOS was green purely because it
    /// happened to spell the carve-out directly.
    ///
    /// Two such literals remain here — `qemu-rs-test` (`baremetal`) and
    /// `contract-monitor-*` (linux) — and both resolve today, VERIFIED on disk:
    /// each artifact sits under the shared group dir at the AMBIENT profile,
    /// which is what `cargo_target_profile_dir()` spells.
    ///
    /// They are one carve-out away from issue 1027. `platform_profile` returns
    /// `Some` for exactly `freertos`, `nuttx` and `nuttx-riscv`; the day someone
    /// adds a fourth for one of these three platforms, the literal silently
    /// names a directory nothing writes and the resolver reports `not prebuilt`
    /// on a freshly built tree. This test is the tripwire for that day, and it
    /// names the sites so the fix has somewhere to start.
    #[test]
    fn the_leaf_profile_literals_only_work_because_their_platforms_have_no_carve_out() {
        for (platform, site) in [
            (
                "baremetal",
                "build_qemu_test — target/thumbv7m-none-eabi/<profile>/qemu-rs-test",
            ),
            (
                "linux",
                "build_contract_monitor_bin — target/<profile>/<bin>",
            ),
        ] {
            assert!(
                nros_cargo_profile::platform_profile(platform).is_none(),
                "`{platform}` has gained a profile carve-out, so the leaf literal in \
                 `{site}` now names a directory nothing writes — this is issue 1027 at \
                 a new site. Resolve it through the manifest row instead: \
                 `groups::select_sole_row` for the artifact ROOT and `row_profile_dir` \
                 for the PROFILE, as `nuttx.rs` and `freertos.rs` already do."
            );
        }
    }

    /// The carve-out set itself, so the tripwire above cannot quietly stop
    /// covering anything (issue 0196's rule: check that the gate still covers
    /// the rule it enforces).
    #[test]
    fn only_freertos_and_nuttx_carve_out_a_profile() {
        let carved: Vec<&str> = [
            "freertos",
            "nuttx",
            "nuttx-riscv",
            "linux",
            "baremetal",
            "threadx-linux",
            "threadx-riscv64",
            "zephyr",
        ]
        .into_iter()
        .filter(|p| nros_cargo_profile::platform_profile(p).is_some())
        .collect();
        assert_eq!(
            carved,
            vec!["freertos", "nuttx", "nuttx-riscv"],
            "the set of platforms with a profile carve-out changed. Every leaf \
             `target/<triple>/<profile>/` literal in this file assumes the AMBIENT \
             profile, so a new carve-out needs its resolver moved onto the row route \
             first (issues 1027, 1045)."
        );
    }

    /// Issue 1454 — the stamp is a date FIRST and `key=value` lines after, and
    /// the reader has to find a key that is not on line 1 without being
    /// swallowed by the shorter key that is a prefix of it.
    #[test]
    fn a_stamp_yields_the_tool_key_it_was_asked_for() {
        let stamp = "2026-09-24T04:39:46Z\n\
                     tool:nros=deadbeef\n\
                     tool:nros-launch-resolve=9a61048813da\n";
        assert_eq!(
            stamped_tool(stamp, "tool:nros-launch-resolve=").as_deref(),
            Some("9a61048813da")
        );
        assert_eq!(
            stamped_tool(stamp, "tool:nros=").as_deref(),
            Some("deadbeef"),
            "the CLI key must not match the longer one that shares its prefix"
        );
    }

    /// The arm that leaves every pre-1454 stamp on disk to the `.inputsig` edge
    /// instead of failing it here: a date-only stamp records NOTHING about the
    /// parser, which is not the same as recording one that disagrees.
    #[test]
    fn a_date_only_stamp_records_no_tool() {
        assert_eq!(
            stamped_tool("2026-09-24T04:39:46Z\n", "tool:nros-launch-resolve="),
            None
        );
    }

    /// Issue 1794 — the Zephyr probe finds the Rust closure on BOTH roads, and
    /// only through archives the build links. Hermetic: a synthetic build root
    /// carrying the three token shapes measured in real `build.ninja` files,
    /// a C archive with no `.d`, and a leftover profile the manifest no longer
    /// names (which a profile-dir walk would have picked up).
    #[test]
    fn zephyr_probe_watches_every_linked_cargo_staticlib() {
        use std::time::{Duration, SystemTime};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mk = |rel: &str, body: &str| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, body).unwrap();
            p
        };
        let src = mk("src/lib.rs", "//! input\n");
        let deps = format!("x: {}\n", src.display());
        // cmake road, relative + `${cmake_ninja_workdir}` + inside a link flag.
        mk("nros-rust/t/p/libnros_c.a", "");
        let c_d = mk("nros-rust/t/p/libnros_c.d", &deps);
        mk("ws/t/p/libnros_ws_runtime.a", "");
        let ws_d = mk("ws/t/p/libnros_ws_runtime.d", &deps);
        let ffi_a = mk("ffi/target/t/q/libffi.a", "");
        let ffi_d = mk("ffi/target/t/q/libffi.d", &deps);
        // a cmake C archive (no `.d`) and a leftover profile nothing links.
        mk("app/libapp.a", "");
        mk("nros-rust/t/old/libnros_c.a", "");
        mk("nros-rust/t/old/libnros_c.d", &deps);
        mk(
            "build.ninja",
            &format!(
                "build zephyr/zephyr.elf: LINK app/libapp.a nros-rust/t/p/libnros_c.a \
                 ${{cmake_ninja_workdir}}ws/t/p/libnros_ws_runtime.a\n  \
                 LINK_FLAGS = -Wl,--whole-archive,{}\n",
                ffi_a.display()
            ),
        );

        let mut found = zephyr_staticlib_dep_files(root);
        found.sort();
        let mut want = vec![c_d, ws_d, ffi_d];
        want.sort();
        assert_eq!(found, want);

        // The closure is gathered whole and deduplicated, with the newer input named.
        let exe_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        let (newer, inputs) = zephyr_rust_inputs(root, exe_mtime);
        assert_eq!(inputs, vec![src.clone()]);
        assert_eq!(newer, Some(src));
    }

    /// A west leaf's image lives under `zephyr_build_root()` and has no
    /// dependency info of its own, so the generic probe
    /// (`require_prebuilt_binary_fresh`) examines nothing and calls a stale
    /// image FRESH (it says so as a "DEGRADED probe" warning). Every resolver
    /// of a west leaf must use `require_prebuilt_binary_fresh_zephyr`, which
    /// watches the leaf's sources, its configure inputs and its Rust closure.
    /// Four resolvers had the generic probe (two log-sink images, isr-wake,
    /// logging-smoke).
    #[test]
    fn no_west_leaf_resolver_uses_the_generic_probe() {
        let src = include_str!("mod.rs")
            .replace("\npub(crate) fn ", "\npub fn ")
            .replace("\nfn ", "\npub fn ");
        let root = concat!("zephyr_build_root", "()");
        let generic = concat!("require_prebuilt_binary_fresh", "(");
        let mut offenders = Vec::new();
        for item in src.split("\npub fn ").skip(1) {
            let body = item.split("\n}\n").next().unwrap_or(item);
            if body.contains(root) && body.contains(generic) {
                offenders.push(body.split('(').next().unwrap_or("?").to_string());
            }
        }
        assert!(
            offenders.is_empty(),
            "west-leaf resolvers using the generic freshness probe, which compares \
             nothing for a west image: {offenders:?}. Use \
             require_prebuilt_binary_fresh_zephyr with the leaf's ZephyrLeafSource."
        );
    }
}
