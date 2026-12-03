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

Under the `NEWSLabNTU` organisation, an agent may also create a fork and its
patch branch, and push its own commits there without asking each time:
fast-forward and linear only, never `--force`. Every such push is reported to
the session coordinating the work.

## Why

A pin to a commit no remote has breaks every clone. Maintainer ruling,
2026-11-02 (it replaced the earlier rule that agents never push fork remotes).
Maintainer policy, 2026-12-03, added fork creation under the organisation, so a
fix no longer waits as a `.patch` file for someone to push it.

## How to apply

A session's own permission layer can still refuse such a push. The session
then reports the refusal and leaves the branch ready; it never works around the
refusal.

The organisation rule covers `NEWSLabNTU` only. A fork on a personal account,
such as the maintainer's `jerry73204` forks, still takes pushes only under the
rule above, and only its owner creates forks there.
