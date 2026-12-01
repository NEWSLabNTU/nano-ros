---
guideline: 29
title: Every supported RMW × language × platform cell has a runtime lane
category: E
legacy:
- E5
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0029 — Every supported RMW × language × platform cell has a runtime lane

## Rule

Every supported combination of RMW, language and platform has a runtime
test lane, or a documented carve-out.

## Why

A claimed-supported cell no test exercises is a claim nobody checks; a
lane for one language but silently not its siblings is a hole.

## How to apply

Cross-read `examples/fixtures.toml`, the `examples/README.md` coverage
matrix and the `rtos_e2e` / convergence-matrix parametrization against the
supported-axis claims in ARCHITECTURE §2. A carve-out lives in a doc or an
issue, never only in memory.
