---
guideline: 19
title: The core is axis-agnostic; RMW and platform cross only their C-ABI bridges
category: C
legacy:
- C5
status: active
source: []
gate: convention
nets:
- git grep -nE 'cfg\(feature = "(rmw|platform)-' -- packages/core
- git grep -niE 'zenoh|cyclonedds|xrce' -- packages/core/nros-node/src packages/api/nros/src
incidents: []
since: 2026-12
---

# GL-0019 — The core is axis-agnostic; RMW and platform cross only their C-ABI bridges

## Rule

The core crates (`nros`, `nros-node`, `nros-c`, `nros-cpp`,
`nros-core`) carry no backend- or platform-specific code and no
`cfg(feature = "rmw-…"/"platform-…")` branch beyond the sanctioned
registration seams. Both axes cross into the core only through their C-ABI
vtable bridges (`nros-rmw-cffi`, `nros_platform_*`).

## Why

Backend code in the core makes every backend a core change, and leaks
low-level types into agnostic code.

## How to apply

Judge each net hit against the registration-seam allowlist. The second
net is names of concrete backends in agnostic layers.
