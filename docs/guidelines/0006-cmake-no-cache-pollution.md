---
guideline: 6
title: CMake cache variables are named so they cannot collide
category: A
legacy:
- A5
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0006 — CMake cache variables are named so they cannot collide

## Rule

A CMake cache variable is named so it cannot collide with another
package's.

## Why

The cache is global: two packages writing one name read each other's value.
Finding a tool is GL-0074.
