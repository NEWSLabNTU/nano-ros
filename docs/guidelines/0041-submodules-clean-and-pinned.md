---
guideline: 41
title: A submodule checkout carries no uncommitted edits
category: G
legacy:
- G1
status: active
source: []
gate:
- tier-preconditions
- submodule-drift
nets: []
incidents:
- 1366
since: 2026-12
---

# GL-0041 — A submodule checkout carries no uncommitted edits

## Rule

A submodule checkout carries no uncommitted edits, and no stale gitignored
tree is left where a build can read it. A change to a submodule is a commit on
the fork's patch branch (GL-0101), never an edit left in the working tree.

## Why

A formatter run over `third-party/`, or a stale ignored root, breaks
builds in ways that look like code bugs (issue 1366).

## How to apply

`tier-preconditions` names a submodule behind its pin. Which trees may be
edited at all is GL-0063.
