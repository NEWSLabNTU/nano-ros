---
guideline: 88
title: After entering a worktree, re-source `activate.sh` and run `just setup-cli`
category: L
status: retired
source: []
gate: convention
nets: []
incidents:
- 466
since: 2026-12
---

# GL-0088 — After entering a worktree, re-source `activate.sh` and run `just setup-cli`

Superseded by GL-0064.

## Rule

After entering a worktree, or switching branch, re-source `./activate.sh`
from it and run `just setup-cli`.

## Why

A worktree inherits the parent checkout's absolute `NROS_*` paths, so a
gate reads one tree's headers while compiling another's sources. The CLI's
source stamp is what fixtures key on (issue 0466), and a stale in-tree CLI fails
the census step of every ninja run.
