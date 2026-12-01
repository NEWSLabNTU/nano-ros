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

For a vendored fork (cyclonedds, netxduo), land the fix with linear history
and push the fork branch first, then bump the superproject pointer. An agent
does not push fork remotes: it commits and rebases locally and leaves the branch
for the maintainer to push.

## Why

A pointer to a commit no remote has breaks every clone. Pushing fork
remotes from an agent is an exfiltration risk.
