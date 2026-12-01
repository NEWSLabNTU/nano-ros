---
guideline: 79
title: Only universal crates go in the central patch file
category: C
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0079 — Only universal crates go in the central patch file

## Rule

A crate goes in `nros-patch.toml` only if it is registry-named in every
consumer's dependency graph: today `nros`, `nros-core` and `nros-serdes`.

## Why

The file is shared by all leaves, and cargo warns "patch `X` was not used
in the crate graph" for every unused entry. RMW, board and driver crates are not
universal: a FreeRTOS entry's graph lacks the Cyclone and XRCE crates.
