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
- rust-test-lint
- out-of-lane-deselected
- workflow-doctor-after-setup
- test:packages/testing/nros-tests/tests/lane_build_covers_run.rs
nets: []
incidents:
- 1758
- "#7284"
since: 2026-12
---

# GL-0036 — `setup → build → test` is complete for each scope

## Rule

For one scope, `just setup <scope>` provisions everything
`just build <scope>` needs, and `just build <scope>` builds every fixture
`just test <scope>` resolves. A missing tool, peer, SDK or fixture fails
(`[UNMET PRECONDITION]`) rather than passing; how a test fails or skips is
GL-0026.

## Why

A `doctor` that says OK where `build` then refuses is the same lie as a
test that passes on absence (issue 1758).

## How to apply

Flag a precondition mapped to no setup step, a fixture the build does not
produce, a probe before the scope check, a NOT VERIFIED reported as a pass.
The audit's own test is to run the chain (README § Auditing, "Chain probe").

A dependency a gate needs, Cargo crates for an offline `cargo metadata`
included, is provided by provisioning: pre-installed in the runner image
(GL-0129) or fetched by `nros setup`. It is never fetched privately inside one
lane's script, which leaves every other lane with the same gap, and a NOT
VERIFIED routed through the skip ledger is not the fix (issue #7284).
