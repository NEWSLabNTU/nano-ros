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
create a merge commit unless asked.

## Why

`main` is linear: the merge queue drops a branch carrying a merge commit.
