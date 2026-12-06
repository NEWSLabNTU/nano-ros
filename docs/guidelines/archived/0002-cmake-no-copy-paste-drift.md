---
guideline: 2
title: CMake logic lives in one file, not copies that diverge
category: A
legacy:
- A1
status: retired
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0002 — CMake logic lives in one file, not copies that diverge

Superseded by GL-0050.

## Rule

The same CMake logic is written once and included, never copied into a
second `.cmake` file where the copies drift apart.

## Why

Copies diverge: a fix lands in one and not the other (the phase-246
generator class).

## How to apply

Sweep `cmake/`, `cmake/platform/*.cmake`, `zephyr/cmake/`, board
`board.cmake`, `NanoRosLink.cmake` and `NanoRosEntry.cmake` for the same
logic in two places.
