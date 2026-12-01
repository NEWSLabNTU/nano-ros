---
guideline: 139
title: A cargo `--target-dir` serves one workspace root
category: B
status: active
source: []
gate: convention
nets: []
incidents:
- 616
since: 2026-12
---

# GL-0139 — A cargo `--target-dir` serves one workspace root

## Rule

A cargo target directory serves exactly one workspace root, derived from
`cargo locate-project --workspace`, never from a path-prefix test.

## Why

`-C metadata` includes the path spelling a crate was reached by, so two
roots sharing a directory get two units of every shared crate. Both define the
one `#[global_allocator]`, and a transitive lookup binds either, intermittently
(issue 0616).

## How to apply

`packages/cli` is a separate workspace inside the repository. A second root
claiming a claimed directory is a host-configure FATAL_ERROR.
