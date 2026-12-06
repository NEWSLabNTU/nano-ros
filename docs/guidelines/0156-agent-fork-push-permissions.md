---
guideline: 156
title: An agent pushes a vendored fork only fast-forward, to its recorded branch
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0156 — An agent pushes a vendored fork only fast-forward, to its recorded branch

## Rule

An agent may push a vendored fork only to the branch its `.gitmodules`
`branch =` names, fast-forward only (`git merge-base --is-ancestor FETCH_HEAD
HEAD` first), and never to `main`, a new branch or with `--force`. Under the
`NEWSLabNTU` organisation it may also create a fork and its patch branch, and
push its own commits there on the same terms. Every such push is reported to
the session coordinating the work.

## Why

A fork push leaves the trusted repository, so its reach is narrow by design:
an append to the line the pin already follows, which anyone can verify.

## How to apply

- Maintainer ruling, 2026-11-02: agents may push the recorded branch,
  fast-forward only. It replaced the earlier rule that agents never push fork
  remotes.
- Maintainer policy, 2026-12-03: agents may create a fork and its patch branch
  under the `NEWSLabNTU` organisation, so a fix no longer waits as a `.patch`
  file for someone to push it.
- The organisation rule covers `NEWSLabNTU` only. A fork on a personal
  account, such as the maintainer's `jerry73204` forks, still takes pushes only
  under the first rule, and only its owner creates forks there.
- A session's own permission layer can still refuse such a push. The session
  then reports the refusal and leaves the branch ready; it never works around
  the refusal.

Split from GL-0062.
