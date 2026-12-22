---
guideline: 153
title: A lockfile moves only when a developer means it
category: C
status: active
source:
- rfc-0104
gate:
- cargo-registry-pins
- seed-cargo-lock
nets: []
incidents:
- 359
- 378
since: 2026-12
---

# GL-0153 — A lockfile moves only when a developer means it

## Rule

A lock moves only through `nros update --crate <name> [--precise <v>]` (or
`just lock-update`, ending in `nros update --pins`), never a bare `cargo
generate-lockfile`.

## Why

A lock is a promise that someone else's build resolves what yours did; a
re-resolve moved 26 leaf locks by 5,388 lines as a "cleanup" (issues
0359/0378).

## How to apply

Enforcement is a set comparison after resolution (`nros build`,
`cargo-registry-pins`). Generated message crates are version `0.0.0`, so a lock
does not assert which ROS install built it.
