---
id: 3161
title: "rmw_coordinate_truth reads any nros_node symbol as an RMW session, so log-arena-probe (boot_report only) fails as linking none of its declared backend"
status: resolved
resolved: 2026-12-08
resolved_in: "the audit keys the RMW layer on `nros_rmw` and `nros_node::executor`, the code that opens a session, not the whole node crate"
type: bug
severity: medium
area: [testing, fixtures]
related: [issue-2472]
found: 2026-12-08
---

## What happens

`rmw_coordinate_truth::a_rows_rmw_is_the_backend_its_artifact_linked` refuses
row `log-arena-probe`: "row declares rmw zenoh, but .../log-arena-probe links
none of it". Seen in tier 2 run 48001059811; it fails solo too.

## Cause

Issue 2472 decides "this program opens a session" from any symbol of the
`nros_node` crate (`RMW_LAYER_CRATES = ["8nros_rmw", "9nros_node"]`). The probe
depends on `nros-node` only for `boot_report`; it opens no session and links no
backend (measured on a built probe: 0 `_z_` and 0 `nros_rmw` symbols, four
`nros_node::boot_report` ones). So the audit reads it as "has the RMW layer,
but none of its declared zenoh". The row's `rmw` value is not the defect, and
phase-581 W9 only moved the probe's boot-report knob.

## Direction

Key the RMW layer on the code that opens a session: `nros_rmw` and
`nros_node::executor`, not the whole node crate. Measured over about 70 built
binaries, only `log-arena-probe` changes classification.

## Resolution (2026-12-08)

`RMW_LAYER_IDENTS` is now `["8nros_rmw", "9nros_node8executor"]`: the node
crate's `executor` module is what opens a session, and both Rust symbol
manglings spell the two identifiers side by side. The selftest gains a
second-format executor symbol and two `boot_report` symbols that must not
count. Over about 70 built binaries only `log-arena-probe` changes
classification; `entry-poc` still counts 453 layer symbols. Built and run on
the probe: the audit passes, as does `log_arena_knob`.
