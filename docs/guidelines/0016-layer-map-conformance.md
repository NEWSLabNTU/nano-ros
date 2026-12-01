---
guideline: 16
title: Dependencies follow the layer map
category: C
legacy:
- C2
status: active
source:
- rfc-0001
- rfc-0012
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0016 — Dependencies follow the layer map

## Rule

Dependencies flow in the direction RFC-0001's layer map gives; no lower
layer reaches up, and `packages/drivers/` keeps RFC-0012's category split.

## Why

An upward dependency couples a layer to everything above it.
