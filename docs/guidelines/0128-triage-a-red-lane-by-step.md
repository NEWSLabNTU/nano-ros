---
guideline: 128
title: Triage a red lane by the step that failed
category: L
status: active
source: []
gate:
- lane-stage-reporting
nets: []
incidents:
- 876
- 1158
since: 2026-12
---

# GL-0128 — Triage a red lane by the step that failed

## Rule

A red lane is triaged by which step failed and how far its pipeline got,
not by its colour: `just nightly-triage`, `just queue-triage` (INFRA vs MINE)
and `just matrix-triage`.

## Why

A uniformly red lane has no signal: a new regression looks like yesterday's
failure (issue 0876), and eight tier-2 runs that all said `failure` reached no
cell (issue 1158).
