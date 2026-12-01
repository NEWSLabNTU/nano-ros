---
guideline: 62
title: Push a vendored fork's branch before bumping its pointer
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0062 — Push a vendored fork's branch before bumping its pointer

## Rule

Land a vendored fork's fix with linear history, push the fork branch first,
then bump the superproject pointer to the pushed commit. An agent may push a
vendored fork only to the branch its `.gitmodules` `branch =` names,
fast-forward only (`git merge-base --is-ancestor FETCH_HEAD HEAD` first), and
never to `main`, a new branch or with `--force`.

## Why

A pin to a commit no remote has breaks every clone. Maintainer ruling,
2026-11-02 (it replaced the earlier rule that agents never push fork remotes).

## How to apply

A session's own permission layer can still refuse such a push. The session
then reports the refusal and leaves the branch ready; it never works around the
refusal.
