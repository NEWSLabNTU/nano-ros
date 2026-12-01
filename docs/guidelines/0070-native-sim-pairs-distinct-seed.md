---
guideline: 70
title: Give each process of a native_sim pair its own `--seed`
category: E
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0070 — Give each process of a native_sim pair its own `--seed`

## Rule

A manual native_sim reproduction of a pair runs each process with a
distinct `--seed`.

## Why

Unseeded processes share entropy, so they get identical GUIDs and ports,
discovery sees the peer as itself, and the run reports a false "no
delivery".
