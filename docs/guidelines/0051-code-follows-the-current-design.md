---
guideline: 51
title: Code follows the current design, not a superseded one
category: I
legacy:
- I2
status: active
source: []
gate:
- retired-spellings
nets: []
incidents: []
since: 2026-12
---

# GL-0051 — Code follows the current design, not a superseded one

## Rule

Implementation follows the Stable RFCs and ARCHITECTURE.md as they are
now, not a superseded pattern (pre-RFC-0043 callback-by-string, pre-RFC-0044
component shapes, a retired launch path).

## Why

Code built on a retired design keeps the retired design alive.
