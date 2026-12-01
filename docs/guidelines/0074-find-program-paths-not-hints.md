---
guideline: 74
title: Fallback locations for `find_program` go in `PATHS`, not `HINTS`
category: A
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0074 — Fallback locations for `find_program` go in `PATHS`, not `HINTS`

## Rule

A `find_program` fallback location (such as `~/.nros/bin`) is listed in
`PATHS`, which is searched after the environment PATH, never in `HINTS`.

## Why

`HINTS` are searched before PATH, so a stale provisioned binary shadows
the in-tree CLI that `activate.sh` wired (a June-era `nros` turned every
`nros_system_generate` west fixture red).
