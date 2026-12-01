---
guideline: 97
title: Stage paths by name, never `git add -A`
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0097 — Stage paths by name, never `git add -A`

## Rule

Stage the paths you changed (`git add <path>…`, or `git add -u <dir>` for
tracked-only edits), never `git add -A` or `git add .`. Read `git status` first,
and stop at a warning rather than push.

## Why

A blanket add scoops up build output and stray directories; twice in one
session it re-added a moved submodule as an embedded repository, a gitlink with
no `.gitmodules` entry that clones as an empty directory.
