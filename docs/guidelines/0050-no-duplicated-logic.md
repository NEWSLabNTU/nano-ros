---
guideline: 50
title: Logic is shared, not copied between crates
category: I
legacy:
- I1
status: active
source: []
gate:
- codegen-range-readers
- platformio-codegen-anchor
- workspace-source-root-lookups
nets: []
incidents: []
since: 2026-12
---

# GL-0050 — Logic is shared, not copied between crates

## Rule

A helper is written once and shared, not copy-pasted across crates.

## Why

Copies are the "fix one, forget the other" class.
