---
guideline: 50
title: Logic is written once and shared, never copied
category: I
legacy:
- I1
- A1
- D1
status: active
source: []
gate:
- codegen-range-readers
- platformio-codegen-anchor
- rt-driver-roads
- sdk-seed-mirrors-live
- workspace-source-root-lookups
nets: []
incidents: []
since: 2026-12
---

# GL-0050 — Logic is written once and shared, never copied

## Rule

A piece of logic is written once and shared: a helper across crates, an
included `.cmake` file, one codegen template per concept. It is never copied
into a second place where the copies drift, and a fix never adds a second
spelling of a test a helper already answers.

## Why

Copies are the "fix one, forget the other" class: a fix lands in one and not
the other (the phase-246 generator class), and codegen templates that drift
produce bindings that disagree about the same message.

## How to apply

- CMake: sweep `cmake/`, `cmake/platform/*.cmake`, `zephyr/cmake/`, board
  `board.cmake`, `NanoRosLink.cmake` and `NanoRosEntry.cmake` for the same
  logic in two places.
- Codegen: the templates for one concept stay in step across languages and
  generators.
- Sweeping every site of a class when fixing it is GL-0055.

Absorbs GL-0002 and GL-0023 (retired).
