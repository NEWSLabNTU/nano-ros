---
guideline: 82
title: A lower bound on a duration is measured on the host clock
category: E
status: active
source: []
gate: convention
nets: []
incidents:
- 2935
since: 2026-12
---

# GL-0082 — A lower bound on a duration is measured on the host clock

## Rule

A test proving that something waited at least N ms times it on the host
clock (`CLOCK_MONOTONIC` in the harness, or the test's own wall clock). A figure
in guest ticks gets only an upper bound or a presence check.

## Why

A simulated kernel (FreeRTOS's POSIX port, QEMU with `-icount`,
native_sim) counts ticks a loaded host delivers late, so a guest-measured
duration comes out short: a 200 ms wait was reported as 132 ms at load 64 on 32
cores (issue 2935).

## How to apply

Assert lower bounds on timing too: an upper-bound-only wake test passes a
`spin_once` that never waited.
