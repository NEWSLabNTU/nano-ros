---
id: 3127
title: "The compliant contract-monitor pair asserts that no rule fires, and release-jitter-runtime fires when the lane's load starves its spin loop"
status: resolved
type: bug
severity: medium
area: [testing, diagnostics]
related: [phase-590]
found: 2026-12-05
resolved: 2026-12-05
---
## Seen
`contract_monitor_parity::contract_monitor_compliant_pair_stays_silent` was one
of two real failures in the tier 2 nightly (pairwise cover) job of run-matrix
47318829483, attempt 2, on `nano-ros-runner-newslab-server-241`, at
the `release/nros12` head after the starter-image budget pick (#5476). It failed after 3.9 s:

```
compliant pair must not report any contract violation on /diagnostics, got:
INFO  nros_node::executor::spin] nros: session open
INFO  contract_monitor_diagsink] cm_diagsink: subscribed; run=18000ms
INFO  contract_monitor_diagsink] DIAG rule=release-jitter-runtime hw=spin level=2
```

## Why this is a flake and not a release red
- The tier 2 (1-wise) job of the same run and attempt passed this test in
  14.7 s, at the same commit and on the same runner.
- The green pairwise run at the previous head, before that pick (run 47015632961,
  attempt 5), passed it too. The diff between the two heads is the
  starter-image budget and docs only.

## Why the design allows it
The test is the compliant twin of the stale/slow pair. Its publisher meets
the two contracts the pair exists to exercise, `max-age-runtime` and
`rate-hierarchy-runtime`, and the test asserts that **no** `DIAG` line of any
rule appears.

`release-jitter-runtime` (`check_release_jitter` in
`packages/core/nros-node/src/executor/monitor.rs`) fires when a spin loop's
release is late by at least one full period. That is a property of the host's
scheduling, not of the contract the pair declares. On a runner at `-P32`
under the pairwise cover, one stall long enough to cost a period is enough.
The rule then reports exactly what happened, correctly. The test's assertion
is wider than what the compliant pair is about.

## What closes this
Pick one and record why:
1. The compliant test asserts silence for the rules the pair is built to
   exercise (`max-age-runtime`, `rate-hierarchy-runtime`). It still prints any
   other rule it saw, so a jitter report is visible and not judged.
2. Keep the assertion as wide as it is, and give the test group a
   `max-threads` that keeps the spin loop's period inside what the runner
   delivers under the lane's load. This is the CLAUDE.md remedy for a start
   race. It costs lane wall-clock, and says nothing about other hosts.

Option 1 matches what the test's doc comment says it proves ("meets both
contracts"). Option 2 keeps the stronger claim but makes it a claim about the
runner. Do not add a retry.

## Resolution (2026-12-05) -- option 1
The compliant test now asserts that neither `max-age-runtime` nor
`rate-hierarchy-runtime` appears, which is what its doc comment says it
proves. Any other rule it saw is printed, not judged. It also drains the
whole 12 s window: `collect_until` returns at the first `DIAG` line, so a
jitter line arriving first used to end the window before a later contract
violation could be seen.

Verified on newslab-server243 with the `contract-monitor` fixture rebuilt:
the test passes (12.6 s, the full window). As a mutation, the compliant
publisher was made 2000 ms stale, and the test failed with
`compliant pair must not report max-age-runtime`.

Option 2 was not taken. A `max-threads` cap would make the stronger claim
true only for the runner it was sized on.
