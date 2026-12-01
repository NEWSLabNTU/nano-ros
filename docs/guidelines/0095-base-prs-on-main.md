---
guideline: 95
title: Base a pull request on `main`, not on another pull request
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0095 — Base a pull request on `main`, not on another pull request

## Rule

Base every pull request on `main`. When it needs a parent's commits,
carry them (cherry-pick, or branch from the parent's head) and let the queue drop
them by patch id once the parent merges. Check the commit count after every
rebase.

## Why

Auto-merge is a property of the base branch: a stacked PR cannot arm it
(`gh pr merge --auto` still exits 0), never enters the queue, and serializes what
the stack was for. A patch-id skip and a silently lost commit look the same until
you count.

## How to apply

`autoMergeRequest` is the only proof that a pull request is armed. The one
thing a stack buys is that a rejected parent cannot ship inside the child.
