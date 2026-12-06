---
guideline: 166
title: Delete build output only after `git check-ignore` confirms each path
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 1524
since: 2026-12
---

# GL-0166 — Delete build output only after `git check-ignore` confirms each path

## Rule

Before deleting a directory as build output, confirm each path with `git
check-ignore -v <path>` and confirm that `git ls-files <path>` lists nothing.
Delete only what both confirm, and only your own output.

## Why

"It is build output" is a belief about a directory, and some ignored
directories hold tracked files: `tmp/` is ignored for new files but holds
committed recipes, and `rm -rf tmp` deleted them (issue 1524).

## How to apply

- Another session's or another worktree's output is not yours, whatever
  `check-ignore` says; ask its owner.
- Deleting to fix a build is GL-0117's question first: a wipe is the exception.
