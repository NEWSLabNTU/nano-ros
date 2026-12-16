---
guideline: 16
title: Dependencies follow the layer map
category: C
legacy:
- C2
status: active
source:
- rfc-0001
gate:
- layer-dependencies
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

## How to apply

`just check layer-dependencies` gives every crate under `packages/` a layer
from `config/layer-map.toml` (its directory's, or a per-crate override with a
reason) and fails on any normal or build dependency that points to a higher
layer. A directory with no layer fails too. A proc-macro crate runs on the host
inside the compiler, so its own dependencies are build-time edges: they are
judged from the map's `proc-macro` layer (host), never linked into an image. An
edge into a proc-macro is still judged at the macro crate's own layer. The upward edges that existed when
the gate landed are in `config/layer-map-ratchet.toml`, each with a tracking
issue; that list only shrinks.
