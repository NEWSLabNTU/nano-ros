---
guideline: 84
title: Numbers are reserved only with the `*-new` recipes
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

# GL-0084 — Numbers are reserved only with the `*-new` recipes

## Rule

A phase, RFC or guideline number is taken only with its reserving recipe
(`just phase-new`, `just rfc-new`, `just guideline-new`), never by reading
the highest number in the tree. An issue is opened on GitHub, which numbers it. The generated
`docs/issues/open.md` is never `git add`ed.

## Why

Reading the highest number is a check-then-act race between sessions that
cannot see each other's branches; it collided six times before the reservation
existed. `open.md` is gitignored so concurrent filings no longer conflict
(issues 0883/0884).

## How to apply

Regenerate the open list with `python3 scripts/gen-issue-index.py`.
Renumber only your own files.
