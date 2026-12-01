---
guideline: 133
title: The executor backing size is stated by its knob, never copied from `nm`
category: B
status: active
source:
- rfc-0002
gate:
- executor-backing-arena-pairing
nets: []
incidents:
- 1145
- 1171
- 1146
since: 2026-12
---

# GL-0133 — The executor backing size is stated by its knob, never copied from `nm`

## Rule

An image that lowers the executor arena states it through
`CONFIG_NROS_EXECUTOR_BACKING_U64S` (paying back exactly 8× it), never a
subtrahend copied from `nm`. A `.bss` growth from moving the arena is reported net
of the heap it replaces.

## Why

The derived size is knob- and target-dependent (87,256 B on mps2_an385 against
88,328 B on native_sim for one conf), so a copied number drifts on the next knob
move (issues 1145, 1171).

## How to apply

The arena is the caller's (a named `.bss` static on Rust boards), not the
task stack. `app_stack_bytes` is measured (issue 1146) and printed at boot; an
undersized FreeRTOS stack shows as `*** MALLOC FAILED ***`, not as a stack
overflow.
