---
guideline: 100
title: Read a fork's remote with `git ls-remote`
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0100 — Read a fork's remote with `git ls-remote`

## Rule

To learn what a fork's remote holds, use `git ls-remote`, or widen the
refspec and re-fetch, never `git branch -r`.

## Why

A submodule clone is often single-branch, so its remote-tracking refs show
one branch however many exist: on 2026-08-31 a pin on the tracked branch looked
like 31 orphan commits.
