---
guideline: 16
title: Dependencies follow the layer map
category: C
legacy:
- C2
status: active
source:
- rfc-0001
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0016 — Dependencies follow the layer map

## Rule

Dependencies flow in the direction RFC-0001's layer map gives; no lower
layer reaches up, and `packages/drivers/` keeps the category split its
[README](../../packages/drivers/README.md) documents
(`packages/drivers/{can,ipc,net,serial}/`, plus a `sys/` category for
kernel or vendor-stack bindings when one exists).

## Why

An upward dependency couples a layer to everything above it.
