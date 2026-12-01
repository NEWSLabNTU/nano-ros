---
guideline: 104
title: Init `play_launch` non-recursively and call the resolver by absolute path
category: F
status: active
source:
- rfc-0060
gate: convention
nets: []
incidents:
- 285
since: 2026-12
---

# GL-0104 — Init `play_launch` non-recursively and call the resolver by absolute path

## Rule

`packages/cli/third-party/play_launch` is initialised non-recursively, and
the `nros-launch-resolve` helper (built by `just setup-launch-resolve`) is
invoked by absolute path, never through `$PATH`.

## Why

Its layer-3 submodules are never built here, and a resolver found on PATH
can be another checkout's (issue 0285).
