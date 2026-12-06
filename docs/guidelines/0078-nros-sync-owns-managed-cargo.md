---
guideline: 78
title: '`nros configure` owns a leaf''s managed cargo config'
category: C
status: active
source:
- rfc-0098
gate:
- cargo-config-tracked
nets: []
incidents:
- 457
- 463
since: 2026-12
---

# GL-0078 — `nros configure` owns a leaf's managed cargo config

## Rule

The managed surface of a Rust leaf's `.cargo/config.toml` (its `include`
of the central `nros-patch.toml`, and the `# nros-managed` patch lines) is
written by `nros configure` and never edited by hand. A moved checkout runs
`nros configure` once.

## Why

Hand edits drift from what `nros configure` writes, and a missing `include` target is
a hard cargo error at manifest parse, so the leaf becomes unreadable four
frames from the cause.

## How to apply

An example has no `.cargo/` at all (GL-0056). In-repo rows are inline in
the tracked config; rows built from the consumer's ament install go in the
gitignored `.cargo/nros-managed-patch.toml` (issues 0457/0463).
The `_require-leaf-includes` preflight names the command to run.
