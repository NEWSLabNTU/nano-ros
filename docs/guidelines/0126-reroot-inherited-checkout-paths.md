---
guideline: 126
title: An inherited path into another checkout is re-rooted here
category: G
status: active
source: []
gate:
- inherited-checkout-paths
nets: []
incidents:
- 1280
- 1391
- 1336
since: 2026-12
---

# GL-0126 — An inherited path into another checkout is re-rooted here

## Rule

A path-valued variable inherited from the environment is kept when it
points outside any checkout, and re-rooted when it points into a different
checkout, through `scripts/lib/checkout-paths.sh` or
`nros_build_paths::reroot_foreign`.

## Why

Paths resolve environment-first, so a worktree build compiled the main
checkout's sources (issue 1280). A lexical prefix rewrite is not the rule:
worktrees nest, and only the deepest owning checkout separates the cases (issue
1391).

## How to apply

"Which checkout" is the marker walk, never `.git`: a worktree's `.git` is a
file (issue 1336).
