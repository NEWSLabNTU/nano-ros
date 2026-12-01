---
id: 3068
title: "`t4_an_overrun_after_arming_is_the_one_stored_violation` reads `[]` when its record is lost to nros-log's hold queue: the test's capture sink is not re-entrant"
status: resolved
type: bug
severity: medium
area: [testing, logging]
related: [issue-2762, issue-2102, issue-2000, issue-3064]
found: 2026-12-01
resolved: 2026-12-01
---

## Measured

Found during issue 3064's load acceptance, on host 241 (session nros 241
manager), 2026-12-01: the nros-node lib test binary at d51ea1931c (features
`alloc,log,sim-time,param-services,lifecycle-services`), run whole under
`cargo test` at load ~200. 1 failure in 3,000 runs:

```
executor::tests::t4_an_overrun_after_arming_is_the_one_stored_violation
the drain hook printed it once: [] (2 record(s) lost to nros-log's hold queue during this test)
left: 0, right: 1   (packages/core/nros-node/src/executor/tests.rs:15716)
```

The executor stored the violation (the `violations_total() == 1` assertion
just above passed); the line the drain hook logged never reached the test's
sink, and `nros_log::early::overflowed()` moved by 2 during the test.

## Why

The test captures through its own `Capture` sink, installed with
`nros_log::init`. `Capture` does not override `LogSink::reentrant`, so it is a
non-re-entrant sink (the default). Since issue 2762, a record that meets a busy
dispatcher goes straight to re-entrant sinks and waits in the hold queue
(`NROS_LOG_EARLY_RECORDS`, builtin 4) only for the others. Under a loaded
parallel run, other tests' threads are logging at the same moment, the queue
fills, and the drain hook's record is counted and lost. The test's own message
already names that case; it can only report it, not survive it. No wait
brings a lost record back.

`Capture`'s `log` pushes into a `std::sync::Mutex` and never logs through
`nros_log`, which is exactly the contract `reentrant() -> true` asks for.

## Sweep

Every test sink in nros-node's lib tests is non-re-entrant today:
`boot_report.rs` `ErrorLogRecorder`; `executor/arena.rs` `CapturingSink`;
`executor/tests.rs` `CapturingSink` (two) and `Capture` (three, t4's
included). Each one that asserts a record arrived has the same exposure.

## Fix direction

Test-side: each capture sink that is safe concurrently and does not log
declares `fn reentrant(&self) -> bool { true }`, so its records bypass the
hold queue. One shared capture-sink helper for nros-node's tests would keep
the next one from forgetting. Acceptance: the same campaign (3,000 runs at
load ~200) with 0 failures, plus the mutation that drops `reentrant` and
brings back a `[]` capture with a nonzero overflow count.

## Resolution

Fixed by the shared re-entrant CaptureSink (this PR); see the fix commit for the change, its tests, its mutation and its sweep. Acceptance is the campaign above at 0 failures, run on a gate host.
