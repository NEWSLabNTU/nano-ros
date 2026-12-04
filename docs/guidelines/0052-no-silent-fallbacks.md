---
guideline: 52
title: No silent fallbacks or swallowed errors
category: I
legacy:
- I3
status: active
source: []
gate:
- compact-log-build-id
nets: []
incidents: []
since: 2026-12
---

# GL-0052 — No silent fallbacks or swallowed errors

## Rule

An error is handled or propagated, never swallowed: no warn-and-continue
where the step must hard-fail, no discarded `Result`, no `|| true` on a step
that matters.

## Why

A swallowed error turns a clear failure into a wrong result later.
