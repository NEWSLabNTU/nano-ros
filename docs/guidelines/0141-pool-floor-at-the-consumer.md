---
guideline: 141
title: A pool's floor belongs to the consumer that names the knob
category: C
status: active
source: []
gate:
- c-array-pool-floors
- c-array-guard-probe
nets: []
incidents:
- 1015
- 1033
- 1131
- 1167
since: 2026-12
---

# GL-0141 — A pool's floor belongs to the consumer that names the knob

## Rule

A pool's minimum size is enforced at the pool (`c_array_pool_floor`,
`cmake/NanoRosPoolFloor.cmake`), with an `#if X < 1 / #error` beside the array
as the backstop, never in the shared derivation.

## Why

A derived count is the image's demand, and zero is a legitimate demand;
whether zero is a legal size is the storage's property. A floor in the derivation
silently defeated a sibling's fix (issues 1015, 1033).

## How to apply

A guard that exists is not a guard that fires (issue 1167):
`c-array-guard-probe` asks the compiler. Rule each knob separately, not by
analogy (issue 1131).
