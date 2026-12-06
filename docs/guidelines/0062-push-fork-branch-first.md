---
guideline: 62
title: Push a vendored fork's branch before bumping its pointer
category: L
status: active
source: []
gate:
- submodule-commits-reachable
nets: []
incidents: []
since: 2026-12
---

# GL-0062 — Push a vendored fork's branch before bumping its pointer

## Rule

Push a vendored fork's patch branch first, then bump the superproject
pointer to the pushed commit. Never record a pointer to a commit no remote
has.

## Why

A pin to a commit no remote has breaks every clone.

## How to apply

How the branch itself is kept is GL-0099; who may push it is GL-0156.
