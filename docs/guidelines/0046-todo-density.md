---
guideline: 46
title: TODO, FIXME and HACK markers name their GitHub issue
category: G
legacy:
- G3
status: active
source: []
gate: convention
nets:
- git grep -nE 'TODO|FIXME|HACK|XXX' -- 'packages/*.rs' 'packages/*.c' 'packages/*.cpp' 'packages/*.h' 'packages/*.hpp' ':!*/generated/*'
incidents: []
since: 2026-12
---

# GL-0046 — TODO, FIXME and HACK markers name their GitHub issue

## Rule

A TODO, FIXME, HACK or XXX in source names the GitHub issue that tracks
it, as `#N`, and the open-issue backlog on GitHub is triaged.

## Why

Untracked markers accumulate and outlive everyone who knew what they
meant.

## How to apply

A marker that names a pre-migration id (`issue 1234`) still resolves:
the migration record (`MIGRATED.jsonl` in `docs/issues`) maps it to its
GitHub number. A new marker names
the GitHub issue. Triage reads the open issues on GitHub, or offline with `just
issues`.
