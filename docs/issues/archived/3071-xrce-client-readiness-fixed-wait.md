---
id: 3071
title: "`bridge_mixed_rmw::test_zenoh_to_xrce_bridge_e2e`'s XRCE listener printed nothing within a fixed 8 s readiness wait under tier-1 load, and the failure named no stage"
status: resolved
type: bug
severity: high
area: [testing, rmw-xrce, ci]
related: [issue-1932, issue-2416, issue-0471]
found: 2026-12-01
resolved: 2026-12-01
---

Release blocker B63 for re-cut 8.

## Seen

Re-cut 7, run-matrix 46630395798, job 142583109591 `tier 1 (cells)` on
`nano-ros-runner-newslab-server-241`, at `af4e2d1169`. Of 332 nextest
failures, 331 were lane skips (`check-skip-budget: ... 331 deselected`), and
the one real failure was this:

```
bridge_mixed_rmw.rs:119: xrce listener did not become ready:
ProcessFailed("xrce-listener-bridge-e2e did not print `Subscriber created for topic:` within 8s. Output:\n")
xrce agent on udp port 49152: still running when the test failed; its last output: (no output)
```

The kept run logs (`build/failed-run-logs/` in the `tier1-junit` artifact):

- The bridge opened its zenoh session, built its XRCE egress node at
  127.0.0.1:49152 and printed `Spinning`, so the Agent was answering.
- The listener's console was empty: not its readiness line, not the
  `XRCE session open: ...` report issue 1932 added, nothing.

The same test passed on the same runner at `a797054dbb` that morning (5.9 s),
at re-cut 6 (16.8 s) and on 11-28 (7.3 s). Nothing between `a797054dbb` and
`af4e2d1169` touches XRCE, the test or the example sources, and the fixtures
were built in the same run. It failed in the lane's densest stretch.

## Why

The readiness marker `Subscriber created for topic:` is printed after the
listener's XRCE session, participant and subscription exist. The client bounds
each of those itself: 3 session attempts x 1000 ms, then 1000 ms per entity,
and on a failure it logs which step ran out (issue 1932) and exits. So a client
that reaches its session open always produces an outcome. An empty console
after 8 s means the listener had not got that far: its process start, under
`nros run --plan`, had not been scheduled in time.

The test asked a different question with a fixed 8 s: "is the whole start-up,
host scheduling included, under 8 s?". The answer swung from 5.9 s to 16.8 s
with host load. And when the answer was no, the failure carried no stage,
because a bare timeout over empty output cannot say whether the Agent, the
session or the process start was missing.

## Why issue 1932's fix did not cover it

Issue 1932 was a different stage with a different signature. There, a stranger
socket held the Agent's leased port, the fixture's bind probe read that as
"listening", and the client's session open failed cleanly after its own
3 x 1000 ms budget with an `rmw_ret error`. Its fix (the probe asks WHO holds
the port) holds here: this Agent owned its port, and the bridge's XRCE session
through it opened. 1932 also added the client's own session-open report. That
report is what this run did NOT print, which places the stall before the
session open, not in it. What 1932 left untouched was the harness's fixed
readiness budget, which is what failed here.

## Resolution

`nros_tests::fixtures::wait_for_xrce_client_ready` waits for an XRCE client's
readiness marker and ends on the client's own outcome:

- the marker: ready;
- the Agent has exited: fails AT ONCE, naming the dead Agent, instead of
  waiting out the client's retries;
- the client exited: fails, quoting its `XRCE session open` report when it gave
  one, and saying it gave none otherwise;
- nothing at all within `XRCE_CLIENT_OUTCOME_WATCHDOG` (45 s): fails, saying
  the client stalled before or inside its session open. This is a watchdog,
  not a readiness budget: the client's own budgets end far inside it.

Every failure carries the Agent's state and output, and the client's whole
output, stdout and stderr together.

Both bridge tests use it: `bridge_mixed_rmw` (the bridge's `Spinning`, which
follows its XRCE egress session, and the listener) and
`declarative_bridge_zenoh_to_xrce` (the listener).

Negative control:
`bridge_mixed_rmw::a_dead_xrce_agent_is_named_as_why_the_listener_never_became_ready`
kills the Agent while keeping its port lease, starts the listener at it, and
requires the failure to name the dead Agent, inside 10 s.

## Sweep, and what is left

Other tests that start a host XRCE client and wait for it with a fixed budget,
counted as `wait_for_output_pattern(` / `expect_ready(` call sites (not every
one is an XRCE readiness wait):

| file | sites |
| --- | --- |
| `xrce_ros2_interop.rs` | 11 |
| `large_msg.rs` | 11 |
| `xrce.rs` | 5 |
| `linux_example_reqresp_e2e.rs` | 4 |
| `linux_board_clock.rs` | 4 |
| `c_xrce_api.rs` | 2 |
| `lifecycle_pair_interop.rs` | 2 |
| `linux_example_pubsub_e2e.rs` | 1 |
| `px4_xrce.rs` | 1 |

They were left for a follow-up to the release fix, and the follow-up below
moved them. The embedded XRCE cells (Zephyr, QEMU) are not host clients of
this shape: their readiness comes from the board banner.

## Follow-up: the sweep, and a guard for the class

Every host XRCE client readiness wait in those nine files now goes through
`wait_for_xrce_client_ready`. A test that runs one client over several RMWs
goes through `wait_for_client_ready`, which is the same wait over XRCE and the
old bounded one elsewhere. The helper takes either Agent (`XrceAgentWatch`:
the UDP `XrceAgent` and the `XrceSerialAgent`), so the serial cells moved too.

What the sweep found besides the fixed budgets:

- Ten of the sites discarded the result (`let _ = …`), so a client that
  never got a session failed later as "no messages" or "no reply". They now
  fail at the wait, naming the stage.
- The two XRCE action-server interop tests waited 8 s for `Action server
  ready`. The `action-server` image never prints that line, and it ran without
  `RUST_LOG`, so it printed no INFO at all. Every run slept 8 s and went on
  unchecked. Both now wait on `ACTION_SERVER_READY_MARKER`, at INFO.
- The `*_starts` probes in `xrce.rs` excused a missing marker while the
  process still ran. A stall is now a failure that names its stage.

Not moved, each with a `// Not an XRCE readiness wait: <why>` line: a result
that follows a request, a zenoh talker in a bridge test, a transition callback
a `ros2 lifecycle set` drove, the clock line of a talker whose samples already
arrived, and the graph-change probe's arming, which waits on discovery after
the session.

Guard: `xrce_readiness_guard::no_test_waits_a_fixed_duration_for_an_xrce_client`
(in `nros-tests`' `fixtures/xrce_agent.rs`). Inside any test function that
holds an XRCE Agent (the type, or a binding named `agent`/`_agent`), it
refuses a `wait_for_output_pattern` or `expect_ready` that has no exemption
line in the 4 lines above it. Its negative control,
`a_fixed_wait_on_an_xrce_client_is_refused`, feeds it the shape (both wait
forms, both Agents, a method that reaches the Agent through `self._agent`), an
exempted wait, and a zenoh-only function. Mutation: putting a fixed wait back
on `xrce.rs`'s talker fails the guard at that line.
