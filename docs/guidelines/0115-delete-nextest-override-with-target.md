---
guideline: 115
title: Delete a test target's nextest override with the target
category: E
status: active
source: []
gate:
- nextest-binary-filters
nets: []
incidents:
- 743
since: 2026-12
---

# GL-0115 — Delete a test target's nextest override with the target

## Rule

When a test target is deleted, its `.config/nextest.toml` overrides are
deleted in the same change.

## Why

A stale `binary()` filter is a parse error that kills every nextest run in
the repository (issue 0743); a stale `test()` filter is silently inert and drops
its timeout and test group.
