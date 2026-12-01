---
guideline: 86
title: Don't use `git stash` as a scratch buffer
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0086 — Don't use `git stash` as a scratch buffer

## Rule

Keep work on a branch and a commit, or in a patch file, not in `git stash`.
If you must stash, run `git stash list` before and after, and pop at once.

## Why

The stash lives in the common `.git` directory, so it is shared across
worktrees: concurrent stashes interleave, and a pop in the wrong tree applies
someone else's diff. A stash also rewrites every file it touches, which starts
the fixture mtime treadmill (GL-0080).
