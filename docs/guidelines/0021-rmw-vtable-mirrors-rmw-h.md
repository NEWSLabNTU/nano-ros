---
guideline: 21
title: The RMW vtable mirrors `rmw.h`
category: C
legacy:
- C7
status: active
source: []
gate:
- rmw-api-parity
- rmw-abi-shape
nets: []
incidents: []
since: 2026-12
---

# GL-0021 — The RMW vtable mirrors `rmw.h`

## Rule

`nros-rmw` / `nros-rmw-cffi`'s vtable covers the concepts of the
official `rmw.h` with names derivable from it and the same ownership and
blocking semantics. An entry with no `rmw.h` counterpart, or a
backend-specific parameter in a signature, needs a recorded reason.

## Why

A vtable that drifts from `rmw.h` makes every backend port a translation
exercise, and semantic drift (blocking where rmw does not) breaks callers.

## How to apply

Coverage and shape are gated (phase-376). The reader judges what the gates
cannot: each `gap` row's reason and tracked issue, and ownership/blocking
semantics. Sample `packages/core/nros-rmw/src/` and
`packages/core/nros-rmw-abi/`.
