---
guideline: 145
title: A consumer of a lane-built artifact names its fixture row
category: E
status: active
source: []
gate:
- fixture-artifact-dir-inputs
nets: []
incidents:
- 1025
since: 2026-12
---

# GL-0145 — A consumer of a lane-built artifact names its fixture row

## Rule

A step that consumes an artifact it did not build locates it by the
fixture row (`nros_fixture_row_artifact_dir_by_id <row-id>`), never by supplying
the row's platform, cargo args and env itself.

## Why

One formula with inputs derived twice: the esp32 packer passed empty args
and env, which agreed until a row gained an env value, and then no esp32 image
could be packed (issue 1025).

## How to apply

Acceptance is still a build, never a gate.
