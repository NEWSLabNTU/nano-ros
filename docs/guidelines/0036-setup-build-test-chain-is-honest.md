---
guideline: 36
title: '`setup → build → test` is complete for each scope'
category: E
legacy:
- E11
status: active
source: []
gate:
- preconditions-provisioned
- tier-preconditions
- lane-contracts
- test-precondition-guards
- no-vacuous-tests
- out-of-lane-deselected
- workflow-doctor-after-setup
- test:packages/testing/nros-tests/tests/lane_build_covers_run.rs
nets: []
incidents:
- 1758
since: 2026-12
---

# GL-0036 — `setup → build → test` is complete for each scope

## Rule

For one scope, `just setup <scope>` provisions everything
`just build <scope>` needs, and `just build <scope>` builds every fixture
`just test <scope>` resolves. A missing tool, peer, SDK or fixture fails
(`[UNMET PRECONDITION]`), and the only skip is `lane_skip!`, decided before
any probe.

## Why

A `doctor` that says OK where `build` then refuses is the same lie as a
test that passes on absence (issue 1758).

## How to apply

Flag a precondition mapped to no setup step, a fixture the build does not
produce, a probe before the scope check, a NOT VERIFIED reported as a pass.
The audit's own test is to run the chain (README § Auditing, "Chain probe").
