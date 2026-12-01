---
guideline: 151
title: A build gets a fixture row, or derives its target dir from one
category: E
status: active
source: []
gate:
- example-leaf-target-dirs
nets: []
incidents:
- 488
since: 2026-12
---

# GL-0151 — A build gets a fixture row, or derives its target dir from one

## Rule

A build gets a `[[fixture]]` row, or derives its target directory with
`nros_fixture_target_dir_flag` and `nros_fixture_row_artifact_dir`, never a
literal, and moves the test-side locator in the same commit.

## Why

A build with no row has no coordinate and so no shared cargo group: a bare
`cargo build` kept re-creating `examples/**/target/` (issue 0488).

## How to apply

A platform's fixture profile is `nros_cargo_platform_profile`; the
staleness probe uses it too, or it rebuilds into a second profile and reads
false-STALE.
