---
guideline: 127
title: Never model git's layout; ask `rev-parse --git-path`
category: G
status: active
source: []
gate:
- git-dir-layout-assumptions
nets: []
incidents:
- 1336
since: 2026-12
---

# GL-0127 — Never model git's layout; ask `rev-parse --git-path`

## Rule

A path inside git's directory is asked with `git rev-parse
--path-format=absolute --git-path <name>`, never built by hand. A `.git`
existence test uses `exists()` / `-e`, never `is_dir()` / `-d`.

## Why

In a worktree `.git` is a file: a watch on `root/.git/index` behind an
`exists()` guard silently watched nothing, so the CLI stamp never refreshed, and
six siblings read the wrong store (issue 1336).
