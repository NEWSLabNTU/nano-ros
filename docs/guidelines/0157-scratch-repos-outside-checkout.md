---
guideline: 157
title: A scratch repository or `TMPDIR` never sits inside a checkout
category: L
status: active
source: []
gate:
- gate-scratch
nets: []
incidents:
- 2240
since: 2026-12
---

# GL-0157 — A scratch repository or `TMPDIR` never sits inside a checkout

## Rule

A gate's or script's scratch repository is created outside every checkout,
through `scripts/build/gate-scratch.sh`, and `TMPDIR` never points inside a
checkout.

## Why

A gate's scratch repository inside a checkout discovered and wrecked the
enclosing checkout (issue 2240): git walks up from the scratch directory and
finds the real repository.

## How to apply

Split from GL-0110, which covers scratch files.
