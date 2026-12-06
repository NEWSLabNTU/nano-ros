---
guideline: 23
title: Codegen templates do not drift apart
category: D
legacy:
- D1
status: retired
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0023 — Codegen templates do not drift apart

Superseded by GL-0050.

## Rule

The codegen templates for one concept stay in step across languages and
generators.

## Why

Template drift produces bindings that disagree about the same message.
