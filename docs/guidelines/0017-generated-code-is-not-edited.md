---
guideline: 17
title: Generated code is never edited by hand
category: C
legacy:
- C3
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0017 — Generated code is never edited by hand

## Rule

Nothing under `*/generated/` is edited by hand; messages come only from
codegen.

## Why

A hand edit is overwritten by the next generation, or silently diverges
from it.
