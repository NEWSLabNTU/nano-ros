---
id: 3081
title: "`build/fixture-classes` is outside every runner-sweep budget, so the fixture volume drains past the floor"
status: open
type: bug
severity: high
area: [ci, build, testing]
related: [issue-2840, issue-1353]
found: 2026-12-02
---

## What happens

On the newslab-118 runner, the release run-matrix 46825298273 (2026-12-02) failed its tier 2 build in 11 s:
`build-test-fixtures: REFUSED — 46 GiB free under …/nros-fixture-tree, below the 60 GiB floor (#5201)`.
That refusal is the floor doing its job. The defect is that nothing kept the volume above it.

The runner's between-job sweep ran just before that job and evicted nothing:

```
fixtures: 266.7 GiB used / 280.0 GiB budget
unbudgeted: 156.8 GiB in no area above — neither budgeted nor evicted
    117.6 GiB  …/nros-fixture-tree/build/fixture-classes
      9.8 GiB  …/nros-fixture-tree/packages/testing
      5.0 GiB  …/nros-fixture-tree/build/metadata-probe
      …
runner-sweep: 156.8 GiB is outside every area (warn at 40.0 GiB).
```

`build/fixture-classes` is the shared per-class cargo build dir that issue 2840 introduced
(`NROS_BUILD_CLASS_ROOT="$(nros_build_root)/fixture-classes"`, scripts/build/workspace-fixtures-build.sh).
It is now the largest single tree on the volume. `scripts/ci/runner-sweep.sh` gives it no area, so it grows
without bound. The sweep only warns, and the warning has said the same thing on every job.

## Why the fixtures budget doesn't cover it

The `fixtures` area budgets the fixture ROWS (each row's artifact root), while a class dir is shared build
state that many rows link from. Evicting it by row recency would be wrong in both directions: a recently used
row keeps its whole class warm, and an old row's eviction frees nothing, because the class dir still holds its
units. It needs its own area.

## Fix

Give `build/fixture-classes` its own sweep area, for example `NROS_SWEEP_BUDGET_FIXTURE_CLASSES_GIB`:

- one entry per class dir;
- least-recently-modified class first, by content mtime, as the fixtures area already does;
- a whole class is evicted, never part of one, because a half-evicted cargo dir rebuilds anyway and costs more
  than it frees.

Also worth asking whether a class dir should be capped per class, with cargo-sweep-style pruning of units
unused for N days, so that one long-lived class can't grow forever.

Separately: `packages/testing` (9.8 GiB) and `build/metadata-probe` (5.0 GiB) are also unbudgeted, which is
the same class (issue 1353's "give the largest entry an area").

## Why the sweep cannot run during a job

The obvious way out, sweeping under a running lane to keep it above the floor, is unsafe, and the sweep
must stay between jobs. A run REUSES a fixture whose freshness probe passes without rewriting it, so a
reused fixture keeps its old mtime. A budget sweep evicts least-recently-modified entries first, which is
exactly the set a running test may be about to read. The only trees run-matrix never reads are the gate
target dirs (about 7 GiB on 118), which isn't enough to matter. So the budget has to hold between jobs,
which is why this dir needs an area of its own.

## Acceptance

- On a runner, the between-job sweep names `fixture-classes` as an area with a budget, and evicts down to it.
- The "unbudgeted" warning on the runner falls below its 40 GiB threshold.
- A regression test, following tests/runner-sweep-eviction-order-tests.sh: a sandboxed class root over budget
  has its oldest class removed whole, and nothing outside the sandbox is proposed.
