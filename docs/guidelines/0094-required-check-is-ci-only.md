---
guideline: 94
title: The required status check is `CI` alone, and is never path-filtered
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0094 — The required status check is `CI` alone, and is never path-filtered

## Rule

The only required status check on `main` is the aggregator `CI`. Never add
a job name to the required set, and never path-filter a required workflow.

## Why

A required check that produces no verdict blocks forever: two pull
requests deadlocked on 2026-08-28.

## How to apply

`main` takes changes only through a pull request and the merge queue; the
flow and the break-glass are in AGENTS.md "Branch policy".
