---
guideline: 109
title: A capability requires what it needs; it never grants it
category: B
status: active
source: []
gate:
- feature-contract
nets: []
incidents: []
since: 2026-12
---

# GL-0109 — A capability requires what it needs; it never grants it

## Rule

A capability that needs a facility requires it (`compile_error!` when it
is absent) rather than enabling it.

## Why

A capability that grants what it needs can never reach its own guard:
`metadata-mode` carried an unreachable `compile_error!` for two phases.

## How to apply

A manifest-reading sweep of capabilities looks complete while half the tree
is red; build the candidates.
