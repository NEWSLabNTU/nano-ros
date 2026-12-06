---
guideline: 163
title: A timing states its cache state, and both sides of a comparison share it
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0163 — A timing states its cache state, and both sides of a comparison share it

## Rule

A reported timing states its cache state: cold, or warm and by what. Two
timings are compared only when both are cold or both are explicitly warm from
the same source. A run never reuses a cache another run has just warmed and
reports the result as a solo or cold number.

## Why

On 2026-12-06 a "solo" run of the `built-feature-sets-clippy` lane took 293 s
against the gate's 1940 s, which read as contention inside the gate. It had
replayed the compiler cache the gate had just filled; cold and alone, the lane
took 653 s. The contention verdict and the cap built on it were withdrawn.

## How to apply

- Before timing, record what is warm: the compiler cache's hit and miss counts
  before and after, and whether the target directory is fresh.
- A cold run gets its own target directory and either an empty compiler cache
  or one whose hits are reported beside the time.
- A timing taken without the environment the gate uses (for example without
  `activate.sh`, GL-0064) is not comparable to one taken with it.
