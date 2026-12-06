---
id: 3139
title: "The RTOS pub/sub cell charged a late first delivery against its session-life count"
status: resolved
type: bug
severity: medium
area: [testing, threadx, ci]
related: [phase-590, 0906, 1013, 1056, 2816, 3135]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen
`rtos_e2e::test_rtos_pubsub_e2e::platform_4_Platform__ThreadxRiscv64::lang_2_Lang__C`
was the one real failure in the tier 2 nightly (pairwise cover) job of a nros12
`run-matrix` run (47555005043, attempt 2) on the `release/nros12` head. The
junit rewrite counted `Real failures: 1 / 1`.

```
threadx_riscv64 c pubsub E2E failed — heard 65 of the 70 samples this cell
requires (talker printed 109 publish lines) within 130s.
```

The same cell passed in attempt 1 at the same commit, in 91.9 s.

## Why
The listener heard `Hello World: 56` through `Hello World: 120` with no gap.
Delivery did not stop part-way. It started late: about 55 samples after the
talker began publishing, and then ran without a break to the end of the wait.

The cell waited for all 70 samples under ONE deadline (`pubsub_window`, 130 s
on QEMU), started when the listener reported ready. That deadline had to cover
two different things:

- **delivery starts**: the talker's boot, network wait and session open, and the
  routing that joins the pair. A loaded runner can slip this by tens of seconds;
- **delivery lasts**: 70 samples at 1 Hz, which is the session-life measurement
  the count exists for (issues 0906/1013/1056).

A late start was paid for out of the session-life count, so a pair that
delivered continuously read as "delivery stopped part-way, which is what a
session that expires looks like", the cell's own failure text.

## Resolution
The wait is two phases with their own budgets:

1. the listener's FIRST sample, under `pubsub_window(platform)`, unchanged values;
2. the remaining samples up to `PUBSUB_MIN_SAMPLES`, under `pubsub_span_budget()`
   (70 s plus 30 s of slack), started at that first sample.

The cell prints how long the first sample took after the listener was ready, so
a slow start is visible on a pass. A cell that never delivers skips the second
wait and fails with the whole transcript. The session-churn assertion is
unchanged; its message now names the time actually waited.

Not answered here: why the first delivery came ~55 s after both nodes were up on
that run. The printed first-sample time is the measurement to collect if it
recurs. On its own it is not a failure the cell asserts on, by design.

## Sweep
Every `collect_until_count` in `packages/testing/nros-tests/tests` was read for a
sample COUNT timed from a start that includes boot or attach. Only this cell
counts samples that way. The others wait for 1 to 4 lines (`interop_e2e`,
`port_templates_e2e`, `services`, `params_per_node_interop`,
`xrce_ros2_interop`, `contract_monitor_parity`, `zephyr_cortex_m_qemu`) or count
a fixed-rate trace after the image is already running (`emulator`'s RTIC levels).
The other `rtos_e2e` cells wait for a ready or terminal line (service, action,
quiet link, late router) or for one sample on each side of an outage (router
restart), not for a count.

```
grep -n "collect_until_count(" packages/testing/nros-tests/tests/*.rs
```
