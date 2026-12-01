---
guideline: 6
title: No cache-variable collisions or scattered `find_program`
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

# GL-0006 — No cache-variable collisions or scattered `find_program`

## Rule

A CMake cache variable is named so it cannot collide with another
package's, and a tool is found once, not by a `find_program` in each file
that needs it.

## Why

Global-cache pollution and scattered lookups find different tools in
different files.
