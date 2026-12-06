---
guideline: 99
title: A fork's patch branch is a patchset, rebased and never squashed
category: L
status: active
source: []
gate:
- fork-deltas
- third-party-is-submodules
nets: []
incidents: []
since: 2026-12
---

# GL-0099 — A fork's patch branch is a patchset, rebased and never squashed

## Rule

A vendored fork's patch branch is a readable patchset on a stable version,
with linear history: new work rebases onto its tip, and its commits are never
squashed. An upstream
contribution of the same fix is a separate line, cherry-picked onto our branch,
never held back waiting for upstream.

## Why

The individual commits are the only record of what we changed and why.
Upstream `main` and our pinned version diverge, so the two versions of a fix
differ in shape by design.
