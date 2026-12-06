---
id: 3135
title: "The Zephyr Cortex-M pub/sub cells killed QEMU at one console line and assumed the other was already printed"
status: resolved
type: bug
severity: medium
area: [testing, zephyr, ci]
related: [phase-590, 0531, 0636, 2816]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen
`zephyr_cortex_m_qemu::zephyr_cortex_m_c_zenoh_pubsub_e2e` was the one real
failure in the tier 2 nightly (pairwise cover) job of a nros12 `run-matrix`
run (47555005043, attempt 1) on the `release/nros12` head after the
starter-image budget pick (#5476). The junit rewrite counted
`Real failures: 1 / 1`.

```
Talker: expected at least 1 published messages, got 0.
Output:
*** Booting Zephyr OS build v3.7.2 ***
[00:00:02.186,000] <inf> net_config: Initializing network
[00:00:02.191,000] <inf> net_config: IPv4 address: 10.0.2.15
```

The test took 6.026 s. In the previous run at the same head it passed in
6.068 s, and in this run its C++ and Rust siblings passed in 4.995 s and
5.613 s.

## Why
`run_pubsub_cell` needs two lines: the `net_config` address line (Zephyr's own
IP stack and the smsc911x driver ran) and the talker's first `Publishing:`.
It waited for ONE of them per language, killed QEMU, then asserted both.

- C and C++ waited on the net line. A comment said the first `Publishing:`
  "reliably lands in the stream BEFORE the boot banner".
- Rust waited on the talker line, because its net line comes first.

Zephyr's logging subsystem flushes `net_config` on its own thread, so the
console order of the two lines is not fixed. Both orderings were already
documented, one per language, which is the sign that neither is a property of
the image. In this run the C image printed the net line first, and QEMU was
killed before the 500 ms timer's first publish reached the console.

This is a start race in the test, not a product fault. A green run that
depends on which thread flushes first is the shape issue 0636 recorded for
the sched-dim cells.

## Resolution (2026-12-06)
- `run_pubsub_cell` waits for both lines, in either order, with
  `QemuProcess::wait_for_output_each` (issue 0636's all-of wait), then asserts
  them. All three languages share one wait and one budget,
  `PUBLISH_BUDGET` (15 s, about 2.5 times the 5.0 to 6.1 s the cells took on
  the loaded tier-2 runner). The `wait_marker` and `budget` parameters are
  gone, so no cell can pick an order again. No retry.
- Sweep: every `collect_until` / `wait_for_output_pattern` in
  `packages/testing/nros-tests/tests` that is followed by an assertion on a
  different line. All other sites wait for the line they assert, read lines a
  single program prints in order, or (the Cortex-M ROS 2 interop cell) wait
  for the net line without killing the guest. One sibling had the same
  assumption: `fvp_runtime_ws` waited for `[telem] tick=` and asserted
  `[ctrl] tick=` was "already in the accumulated output". It now waits for the
  ctrl line too when it is not there yet. Under issue 2816 the pattern wait
  carries what came after its line, so the old test could also miss a ctrl
  line printed in the same write as telem.
