---
guideline: 48
title: RFC, phase and issue references resolve
category: H
legacy:
- H2
status: active
source: []
gate:
- markdown-links
nets: []
incidents: []
since: 2026-12
---

# GL-0048 — RFC, phase and issue references resolve

## Rule

Links between RFCs and phases resolve, no doc is orphaned, and an item
marked archived is in `archived/`. An issue is referenced as GitHub `#N`; a
link to a frozen `docs/issues/` file still resolves.

## Why

A dead cross-link hides the record a reader was sent to find.

## How to apply

Issues moved to GitHub with the migration (RFC-0149 D3), so a new reference
names the GitHub number, never a new `docs/issues/` path. The frozen files stay
where they are, so existing links keep resolving; `markdown-links` checks
them.
