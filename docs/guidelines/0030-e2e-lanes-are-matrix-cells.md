---
guideline: 30
title: Runtime e2e lanes are cells of the declared matrix
category: E
legacy:
- E6
status: active
source:
- rfc-0051
gate:
- test:packages/testing/nros-tests/tests/matrix_fixture_coverage.rs
nets: []
incidents: []
since: 2026-12
---

# GL-0030 — Runtime e2e lanes are cells of the declared matrix

## Rule

Every runtime end-to-end lane is a cell of the declared test matrix
(platform × language × RMW × workload), consumed from the matrix tables, not
a hand-written per-cell test file.

## Why

Hand-picked fixtures fall out of the coverage accounting.

## How to apply

Detect a new `tests/*_e2e.rs` that spawns a fixture pair without
consuming `matrix::CELLS` (baked cells) or `interop::CELLS` (peer and bridge
cells, phase-324).

The test-file count grows only with new matrix cells. Record the
`nros-tests/tests/` file count in each findings log; an upward trend with no new
matrix cells is a finding, since micro-test files multiply without adding
coverage.
