//! RFC-0051 / phase-295 W2 — the ONE standard-node output checker.
//!
//! Every example node follows the stock ROS 2 demo behavior contract
//! (`talker`/`listener`, `add_two_ints`, Fibonacci action), so ONE checker
//! asserts them all — replacing the ~55 inline copies of the same
//! wait-ready → collect → count → assert dance the 2026-07-17 survey found
//! across the per-cell e2e files, and the 22 hardcoded `"Received:"`
//! literals (every marker string lives in [`crate::output`]; a grep gate
//! keeps it that way — audit GL-0031).
//!
//! The checker is TRANSPORT- and PEER-agnostic: it reads process output.
//! The same functions assert a nano-ros listener, a `ros2 topic echo`
//! stream, or a `demo_nodes_cpp` peer in the interop lanes — behavioral
//! interchangeability with the ROS 2 demos is the contract being pinned.

use crate::{matrix::Workload, output};

/// Which side of the pair a process plays.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Role {
    /// talker / service server / action server — the side that must be
    /// READY before the peer starts.
    Producer,
    /// listener / service client / action client — the side whose output
    /// proves delivery.
    Consumer,
}

/// The ready marker to wait for before starting the peer (`None` = the
/// role has no ready contract for this workload — start immediately).
pub fn ready_marker(workload: Workload, role: Role) -> Option<&'static str> {
    match (workload, role) {
        (Workload::Pubsub, Role::Producer) => Some(output::TALKER_READY_MARKER),
        (Workload::Service, Role::Producer) => Some(output::SERVICE_SERVER_READY_MARKER),
        (Workload::Action, Role::Producer) => Some(output::ACTION_SERVER_READY_MARKER),
        // Listeners print nothing until traffic arrives; clients drive.
        _ => None,
    }
}

/// The delivery marker whose occurrences prove the workload ran.
pub fn delivery_marker(workload: Workload) -> &'static str {
    match workload {
        Workload::Pubsub | Workload::EntryPubsub | Workload::CustomMsg | Workload::Multihost => {
            output::LISTENER_LOG_PREFIX
        }
        // Remap: the external int32-sink on the REMAPPED topic proves delivery.
        Workload::RealtimeSchedTasks | Workload::Qos | Workload::Remap => {
            output::INT32_LISTENER_LOG_PREFIX
        }
        Workload::Service => output::SERVICE_RESULT_PREFIX,
        Workload::Action => output::ACTION_RESULT_PREFIX,
        // Logging / params / lifecycle / safety lanes assert their own
        // marker sets from `output`; delivery here means "the demo's
        // final line appeared".
        Workload::Logging => output::LISTENER_LOG_PREFIX,
        // The node's own boot-order line, from the entry's stdout.
        Workload::BeforeBoot => output::WS_BEFORE_BOOT_MARKER,
        Workload::Params | Workload::Lifecycle | Workload::Safety => output::LISTENER_LOG_PREFIX,
        // Not delivery at all — the fixture's own verdict line. `assert_delivery`
        // counting it once is exactly the contract.
        Workload::Errno => output::ERRNO_ISOLATION_PASS,
        // Also a verdict rather than delivery: a discovery workload proves it
        // SAW the peer, which no message count can express.
        Workload::Graph => output::GRAPH_PROBE_SAW,
        // Also a verdict rather than delivery, and a two-sided one: the probe
        // reaching READY means every advertised-state slot answered, which is
        // what the test then puts to a live peer. It says nothing about
        // whether the peer agreed — that comparison is the test's, not a
        // marker count's.
        Workload::AdvertisedState => output::ADV_PROBE_READY,
        // Also a verdict: the evidence is that a status event reached an
        // application callback at all, which no message count can express.
        Workload::QosEvents => output::QOS_EVENT_LIVELINESS_CHANGED,
        // Not delivery either — there is no peer (issue 1384). The image's own
        // publish line is the evidence that its eager publisher was CREATED on
        // an executor-bound node and is being driven; nothing receives it.
        Workload::ExecutorBoundNode => output::INT32_TALKER_LOG_PREFIX,
        // A verdict, not delivery (issue 2452): the image prints its link's
        // callback counts once the session has closed, and exits 0 only when
        // every callback fired.
        Workload::CustomLink => output::CUSTOM_LINK_COUNTS_HEADER,
        // GitHub #6656. Not delivery from one peer: the consumer counts every
        // merged output and both chains with its own sinks. The marker is the
        // image's boot line, logged when its first node registers.
        Workload::ChainMerges => output::CHAIN_MERGES_BOOT_MARKER,
        // No peer either (issue 1795): the carrier image's own publish line is
        // the evidence that the road linked, booted and drove the component.
        Workload::TypedCarrier => output::TYPED_CARRIER_SENT_PREFIX,
        // The ported program's own publish line, which is the upstream
        // tutorial's text rather than ours (phase-482 W3). Nothing receives it
        // in-cell: the subject is that the unmodified program runs at all.
        Workload::Port => output::CPP_PORT_PUBLISH_MARKER,
        // The smoke node's Int32 topic, received by the host `int32-sink`.
        Workload::PortSmoke => output::INT32_LISTENER_LOG_PREFIX,
        // The monitor's own diagnostics, received by the host diagsink. Its
        // full contract (stale first, then live per topic) is the test's.
        Workload::PortMonitor => output::CONTRACT_MONITOR_DIAG_PREFIX,
        // The workspace port's Int32 topic, received by the host `int32-sink`
        // (phase-518 W4).
        Workload::PortWorkspace => output::INT32_LISTENER_LOG_PREFIX,
        // Not the image's output at all: the image has no console. The
        // decoder's verdict over a dump of the halted guest (issue 1036).
        Workload::BootReport => output::BOOT_REPORT_ARENA_EXHAUSTED,
        // Not delivery: the witness's own count of executor wakes over its
        // window (phase-521 W7). The test parses and bounds it.
        Workload::IdleWake => output::IDLE_WAKE_RESULT_PREFIX,
        // Not delivery: the boot road reached `Executor::open` (phase-511 A6).
        // There is no peer, so the open's own banner is the evidence.
        Workload::BoardEntryBoot => output::EXECUTOR_OPEN_REACHED,
        // No peer (#6499): the board-import image's own line is the evidence
        // that the imported board linked the runtime and reached `main`.
        Workload::BoardImport => output::BOARD_IMPORT_SMOKE_OK,
        // Not delivery: the drain hook's verdict line (phase-544 W2). Which
        // rule, how many and in what order is the test's.
        Workload::ViolationChannel => output::CONTRACT_VIOLATION_PREFIX,
        // Not delivery: the open's own account of giving up, naming its
        // budget (issue 2389). How long it took is the test's.
        Workload::ConnectBudget => output::ZENOH_OPEN_BUDGET_SPENT_PREFIX,
        // Not delivery: the urgent level's report of its worst wait for the
        // executor's lock (GitHub #6820). The bound is the test's.
        Workload::PassTailHandoff => output::PASS_TAIL_HANDOFF_PREFIX,
        // Not delivery: the client's last outcome line, a request sent from a
        // timer callback timing out (GitHub #7437). The bound is the test's.
        Workload::AsyncServiceClient => output::CALLBACK_TIMEOUT_PREFIX,
    }
}

/// Assert the consumer-side output proves the workload delivered.
///
/// Panics with the cell-diagnosable message shape (`expected ≥N …` +
/// the full output) every current per-cell file hand-rolls. For pubsub
/// workloads this ALSO checks payload monotonicity via the `output`
/// parsers (the stock-demo counter contract).
pub fn assert_delivery(workload: Workload, out: &str, min_events: usize) {
    match workload {
        Workload::Pubsub | Workload::EntryPubsub => {
            output::assert_listener(out, min_events);
        }
        Workload::Service => {
            let n = crate::count_pattern(out, output::SERVICE_RESULT_PREFIX);
            assert!(
                n >= min_events,
                "expected ≥{min_events} `{}` lines, got {n}.\nOutput:\n{out}",
                output::SERVICE_RESULT_PREFIX
            );
        }
        Workload::Action => {
            output::assert_action_client(out);
        }
        _ => {
            let marker = delivery_marker(workload);
            let n = crate::count_pattern(out, marker);
            assert!(
                n >= min_events,
                "expected ≥{min_events} `{marker}` lines, got {n}.\nOutput:\n{out}",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pubsub_delivery_asserts_monotonic() {
        let out = format!(
            "{}\n{}\n{}\n",
            crate::output::listener_line(1),
            crate::output::listener_line(2),
            crate::output::listener_line(3)
        );
        assert_delivery(Workload::Pubsub, &out, 3);
    }

    #[test]
    #[should_panic]
    fn pubsub_delivery_fails_short() {
        let out = crate::output::listener_line(1);
        assert_delivery(Workload::Pubsub, &out, 2);
    }

    #[test]
    fn service_delivery_counts_results() {
        let out = format!("{}\n", crate::output::service_result_line(5));
        assert_delivery(Workload::Service, &out, 1);
    }

    #[test]
    fn ready_markers_only_for_producers() {
        assert!(ready_marker(Workload::Pubsub, Role::Producer).is_some());
        assert!(ready_marker(Workload::Pubsub, Role::Consumer).is_none());
        assert!(ready_marker(Workload::Action, Role::Producer).is_some());
    }
}
