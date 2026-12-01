---
guideline: 85
title: A resolved issue's digest goes in its archived file
category: L
status: active
source: []
gate:
- issue-index
nets: []
incidents:
- 883
since: 2026-12
---

# GL-0085 — A resolved issue's digest goes in its archived file

## Rule

When an issue is resolved, its digest goes in `docs/issues/archived/<id>-*.md`,
never in `docs/issues/README.md`, whose "Recently resolved" block is frozen.

## Why

Every entry was prepended at the same offset of one shared file, so two
sessions resolving issues on one day conflicted by construction (issue 0883's
class).

## How to apply

Read the list with `just issues --all --status resolved`, which is derived
from the files.
