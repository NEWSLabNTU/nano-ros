---
guideline: 92
title: Report which tier you ran
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0092 — Report which tier you ran

## Rule

When reporting a result, say which tier ran (`check fast`, `ci gate`, tier
1, tier 2, nightly, full). Never report a tier-1 green as if it were a sweep.

## Why

Green tier 1 means the logic and the seams are sound, not that it builds on
the targets. A smaller instruction followed honestly beats a sweep claimed and
not run.
