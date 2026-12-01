---
id: 3074
title: "`rmw_coordinate_truth::a_rows_entry_registers_its_nodes_at_runtime` ran every xrce row against one shared XRCE Agent, so an action client's entity create timed out behind its neighbours and read as a `NodeRegister` defect"
status: resolved
type: bug
severity: high
area: [testing, rmw-xrce, ci]
related: [issue-1295, issue-1690, issue-1819, issue-2420, issue-3071]
found: 2026-12-02
resolved: 2026-12-02
---

Release blocker B64 for re-cut 9.

## What fails

Re-cut 8's tier 1 (run-matrix 46701731305, job 142836835140, at
`b489f2b76b`) failed once:

```
1 generated entry opened a session and could NOT register its nodes (issue 1295's shape — the coordinate and the symbols are both green here):
  workspace-rust-native-action-client-xrce (xrce) — …/linux_action_client_xrce_entry
      nros: application error: NodeRegister("action_client_pkg")
xrce agent on udp port 39225: still running when the test failed; its last output (…):
  [xrce-agent] (no output)
```

The test had passed on all 11 earlier tier-1 runs checked (45868144195 to
46630395798, re-cut 7 included). Nothing between re-cut 7 (`af4e2d1169`) and
re-cut 8 touches XRCE node or entity registration. The XRCE backend changed
only in issue 2978's publish-size bound. nros-node changed only in
`env_identity.rs` (issue 3064). In production that file's per-thread test
view is never set, so it reads exactly what it read before.

## Why

The test started ONE `XrceAgent::start_unique()` for every xrce row and ran
the rows on a pool of 8. The Agent handles one create request at a time
across all its clients. Each client waits at most
`XRCE_ENTITY_CREATION_TIMEOUT_MS` (1 s) for each create's answer. An action
client confirms the most entities, so it is the row most likely to have one
answer arrive past 1 s while its neighbours queue on the same Agent. The
run's own timing line agrees: the five slowest of 159 rows were all XRCE
(2.6, 2.3, 2.2, 2.2 and 1.8 s). The Agent was alive and silent, which is how
an Agent behind on its work looks.

Two things made the failure unreadable from CI:

- The register-failure verdict kept only the `NodeRegister` line and dropped
  the entry's output. Issue 2420 gave the no-session verdict an output tail,
  but not this one.
- The XRCE backend's publisher, subscriber and service creates return a
  failed confirm without logging it. Only participant create (issue 1932)
  names its status. So a timeout and an Agent refusal both arrive as the
  same opaque `NodeRegister("<pkg>")`.

## Fix

Test-side only:

- Every row that dials an Agent at run time (an xrce row, or a bridge with an
  xrce endpoint) gets its own `start_unique()` Agent. The zenoh router stays
  shared, and so does an Agent on a port an image bakes, because the image
  names that port.
- The fixed 1 s settle after starting the Agent is gone. `start_unique`
  returns once the Agent's own socket holds the port
  (`wait_until_listening`).
- Both failure verdicts carry the entry's last lines and a report of the
  row's own Agent: its port, whether it was still running, and its last
  output.

Unchanged on purpose:

- `XRCE_ENTITY_CREATION_TIMEOUT_MS` stays at 1 s. It is a product budget, and
  a wait sized so a test passes is a retry by another name (the 2026-11-02
  ruling).
- The create-failure logging in `publisher.c`, `subscriber.c` and
  `service.c` is right but is product source, so it lands after the nros12
  cut.

Sweep: `rmw_coordinate_truth.rs` is the only test in nros-tests that shares
one Agent across a pool of independent clients. `xrce_concurrent_entities`
shares one session across threads on purpose (issue 1734). Every other XRCE
test starts its own Agent for a pair or a set of clients that must meet on
it.
