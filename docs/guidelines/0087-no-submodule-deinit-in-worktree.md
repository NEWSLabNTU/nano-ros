---
guideline: 87
title: Never `git submodule deinit` in a linked worktree
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 2505
since: 2026-12
---

# GL-0087 — Never `git submodule deinit` in a linked worktree

## Rule

Never run `git submodule deinit` in a linked worktree. Remove a finished
worktree with `just worktree-prune` or `git worktree remove --force`.

## Why

A submodule's registration lives in the config every worktree shares, so a
deinit in one unregisters it in all of them, the main checkout included, and a
sibling's next gate refuses on "unmet provisioning" (issue 2505).

## How to apply

`just setup-worktree` and the lane preflight name the `deregistered` state
and re-register it without touching the checkout.
