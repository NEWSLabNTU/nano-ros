---
guideline: 81
title: A bisect step reproduces the failing environment's protocol
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 268
since: 2026-12
---

# GL-0081 — A bisect step reproduces the failing environment's protocol

## Rule

A bisect step runs the same protocol as the environment that failed. A
first-bad commit that cannot cause the symptom means the verdicts tracked a
confounder: rerun one revision several times under both protocols before
trusting any boundary.

## Why

Issue 0268: every step that wiped caches and rebuilt clean went green, so
the bisect converged on a docs-only commit while the real defect was a stale
generated header in incremental trees.

## How to apply

When one symptom is debugged from two sides at once, reconcile the root
causes before landing a fix; a plausible but wrong story can motivate a fix
that masks the real defect.
