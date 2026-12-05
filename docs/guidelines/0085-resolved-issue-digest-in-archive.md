---
guideline: 85
title: A resolved issue is closed by the PR that resolves it
category: L
status: active
source: []
gate:
- issue-index
nets: []
incidents:
- 883
since: 2026-12
---

# GL-0085 — A resolved issue is closed by the PR that resolves it

## Rule

An issue is resolved by the PR that fixes it: the PR body says `closes #N`, and
the merge closes the issue. The PR and the issue's closing comment are its
record. Nothing goes in `docs/issues/`; its files, `README.md`'s "Recently
resolved" block included, are frozen history from before the migration
(RFC-0149 D3).

## Why

Every entry was prepended at the same offset of one shared file, so two
sessions resolving issues on one day conflicted by construction (issue 0883's
class). A closed GitHub issue has one record and no shared file.

## How to apply

A work item's PR closes its sub-issue the same way, which ticks its parent's
progress bar. Read closed issues on GitHub, or in the issues mirror with
`just issues`.
