---
guideline: 159
title: The diff picks the tier; there is no knob
category: L
status: active
source: []
gate:
- gate-tier
- quick-scope
nets: []
incidents: []
since: 2026-12
---

# GL-0159 — The diff picks the tier; there is no knob

## Rule

The tier a change runs is decided by its diff: `check fast` for
documentation, clippy plus the `rdeps()` unit tests of the changed packages
for a diff inside packages, and the full `just ci gate` otherwise. Nobody picks
a smaller tier by hand. The merge queue's batch run is the full verdict.

## Why

A tier chosen by hand is chosen by optimism. A diff the scripts cannot
classify takes the full gate, so the cheap tiers can only be reached by a diff
that has earned them.

## How to apply

- `python3 scripts/ci/quick-scope.py --explain` prints the tier the diff
  earns, without building anything. How the scripts decide is in
  [CI conventions](../../book-internals/src/dev-env/ci-conventions.md#how-just-ci-quick-picks-the-tier).
- A local `just ci gate` beyond what the diff earns is a debugging tool, for
  reproducing a queue red. Run `just ci` when the change earns fixture-backed
  coverage.
- A `full` tier on a host whose free disk is near the gate's disk floor goes to
  a gate host with room. The push still runs its pre-push `check fast` locally.

Split from GL-0058.
