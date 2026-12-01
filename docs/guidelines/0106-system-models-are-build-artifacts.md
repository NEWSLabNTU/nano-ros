---
guideline: 106
title: SystemModels are build artifacts, never committed
category: C
status: active
source: []
gate:
- no-tracked-models
nets: []
incidents:
- 380
since: 2026-12
---

# GL-0106 — SystemModels are build artifacts, never committed

## Rule

A SystemModel is never committed or referenced by path. It is resolved
into `<ws>/build/nros/models/<bringup>/`; an entry names its input (the launch),
and a consumer locates the model with `nros_orchestration_ir::model_location`.

## Why

Committed models were hand-edited and drifted (issue 0380); banning them is
the structural fix.
