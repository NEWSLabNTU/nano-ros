---
guideline: 119
title: A dist row's floor is measured off the artifact
category: F
status: active
source:
- rfc-0099
gate:
- workflow-lint
nets: []
incidents: []
since: 2026-12
---

# GL-0119 — A dist row's floor is measured off the artifact

## Rule

A dist row's `floor` (glibc, glibcxx, macOS) is read off the built
artifact with `scripts/sdk/measure-dist-floor.py`, never off the runner that
built it.

## Why

`host_key()` has no OS version, so `nros setup` compares the host with the
floor before downloading and falls back to source with the reason; a floor read
off the runner is the runner's, not the artifact's.

## How to apply

`apt` may be per-release (`apt = { default = [..], noble = [..] }`, and
`noble = []` means "not packaged there"); Python reads it only through
`scripts/lib/index_packages.py`.
