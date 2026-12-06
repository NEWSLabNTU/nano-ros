---
guideline: 158
title: A one-shot script that is kept lives in `scripts/oneshot/`
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 1524
since: 2026-12
---

# GL-0158 — A one-shot script that is kept lives in `scripts/oneshot/`

## Rule

A one-shot migration script that is committed lives in `scripts/oneshot/`,
never in `tmp/`.

## Why

Scripts kept in `tmp/` were deleted by an `rm -rf tmp` (issue 1524).

## How to apply

Split from GL-0110.
