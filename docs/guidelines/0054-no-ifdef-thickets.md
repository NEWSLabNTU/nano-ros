---
guideline: 54
title: No platform `#ifdef` thickets
category: I
legacy:
- I5
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0054 — No platform `#ifdef` thickets

## Rule

Per-platform differences go behind a capability or trait seam, not
sprawling `#ifdef` chains.

## Why

Thickets grow a branch per platform and are tested on one.
