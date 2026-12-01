---
guideline: 4
title: CMake features respect the 3.22 floor
category: A
legacy:
- A3
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0004 — CMake features respect the 3.22 floor

## Rule

A CMake feature newer than the 3.22 floor is guarded, and
`cmake_minimum_required` is consistent across the tree.

## Why

`$<LINK_LIBRARY:…>` needs 3.24; used unguarded it breaks every 3.22 host.
