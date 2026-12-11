---
guideline: 84
title: Numbers are reserved only with the `*-new` recipes; GitHub numbers issues
category: L
status: active
source: []
gate:
- issue-ids
nets: []
incidents:
- 883
- 884
since: 2026-12
---

# GL-0084 — Numbers are reserved only with the `*-new` recipes; GitHub numbers issues

## Rule

An RFC or guideline number is taken only with its reserving recipe
(`just rfc-new`, `just guideline-new`), never by reading the highest number in
the tree. No phase number is taken at all: phase documents are frozen history,
and a design's work is a GitHub tracking issue with sub-issues (#6323). An issue is a GitHub issue, and its number is the
one GitHub gives it (RFC-0149 D3); no file in `docs/issues/` is written for it.

## Why

Reading the highest number is a check-then-act race between sessions that
cannot see each other's branches; it collided six times before the reservation
existed. Issues moved to GitHub with the migration, which numbers them on
creation, so they need no reservation.

## How to apply

File an issue with `gh issue create`, with its `A-`, `C-` and `P-` labels.
`docs/issues/` holds the files from before the migration, frozen. Renumber only
your own files.
