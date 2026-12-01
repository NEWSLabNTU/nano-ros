---
guideline: 42
title: Count with `git ls-files` or `git grep`, never `find` from the root
category: G
legacy:
- G1
status: active
source: []
gate:
- repo-root-walk-scope
nets: []
incidents:
- 1565
since: 2026-12
---

# GL-0042 — Count with `git ls-files` or `git grep`, never `find` from the root

## Rule

Repository counts use `git ls-files` or `git grep`, never `find` from the
checkout root.

## Why

`find` walks `.claude/worktrees/*` and every submodule, and counts other
repositories (issue 1565).

## How to apply

For untracked artifacts, scope a `find` to a build directory, or use
`python3 scripts/lib/repo_walk.py PATTERN…`, which stops at every nested
repository.
