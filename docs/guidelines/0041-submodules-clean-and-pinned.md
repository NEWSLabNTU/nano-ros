---
guideline: 41
title: Submodules sit at their pin, unedited
category: G
legacy:
- G1
status: active
source: []
gate:
- tier-preconditions
nets: []
incidents:
- 1366
since: 2026-12
---

# GL-0041 — Submodules sit at their pin, unedited

## Rule

A submodule sits at its pinned commit with no local edits, and no stale
gitignored tree is left where a build can read it.

## Why

A formatter run over `third-party/`, or a stale ignored root, breaks
builds in ways that look like code bugs (issue 1366).

## How to apply

`tier-preconditions` names a submodule behind its pin.
