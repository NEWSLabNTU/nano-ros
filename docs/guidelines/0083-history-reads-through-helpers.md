---
guideline: 83
title: Old trees are read through the history helpers
category: L
status: active
source: []
gate:
- history-object-reads
nets: []
incidents:
- 2442
since: 2026-12
---

# GL-0083 — Old trees are read through the history helpers

## Rule

A gate that reads old trees (`git log -- <path>`, `--name-status`,
`ls-tree`, or `show`/`diff` of a non-HEAD revision) goes through
`scripts/lib/git_history.py` or `git-history.sh` (`tree_present`,
`history_git`).

## Why

CI's history is treeless, not shallow (`--filter=tree:0`): every commit is
there, but old trees are fetched one object at a time (issue 2442).
