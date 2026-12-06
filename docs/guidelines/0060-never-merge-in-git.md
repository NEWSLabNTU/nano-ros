---
guideline: 60
title: Never create a merge commit
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0060 — Never create a merge commit

## Rule

Integrate with `git pull --rebase` or `git fetch` plus `git rebase`; never
create a merge commit unless asked. After a rebase, an agent may update its OWN
pull-request branch with `git push --force-with-lease`; never `main`, another
session's branch, or a fork's patch line.

## Why

`main` is linear: the merge queue drops a branch carrying a merge commit. A
rebased branch can only be published by replacing the old head.

## How to apply

- User ruling, 2026-12-05: an agent may force-push its own pull-request branch
  with `--force-with-lease` after a rebase. The lease refuses the push if the
  remote moved, so nobody else's commit is lost.
- A session whose permission layer refuses the force-push pushes a new branch
  and opens a replacement pull request instead; it never works around the
  refusal.
- A fork's patch line is GL-0099 and GL-0102.
