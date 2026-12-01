---
guideline: 96
title: Never wait idle on CI
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0096 — Never wait idle on CI

## Rule

While a pull request's checks, gate or queue run, start the next item; if it
needs the in-flight commits, branch from that head and push it later as its own
PR on `main`. Watch the in-flight job with a background monitor, not a foreground
wait. A red result comes first.

## Why

User ruling, 2026-11-07: CI time is not a reason to stop working.
