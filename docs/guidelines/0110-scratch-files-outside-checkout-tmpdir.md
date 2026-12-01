---
guideline: 110
title: Scratch files go in the project's `tmp/`; `TMPDIR` never points into a checkout
category: L
status: active
source: []
gate:
- gate-scratch
nets: []
incidents:
- 2240
- 1524
since: 2026-12
---

# GL-0110 — Scratch files go in the project's `tmp/`; `TMPDIR` never points into a checkout

## Rule

Files you write for scratch go in `$project/tmp/` (gitignored, holding no
tracked file), written with Write/Edit rather than a heredoc. Never point
`TMPDIR` inside a checkout. One-shot migration scripts that are kept live in
`scripts/oneshot/`.

## Why

A gate's scratch repository inside a checkout discovered and wrecked the
enclosing checkout (issue 2240). Scripts kept in `tmp/` were deleted by an `rm
-rf tmp` (issue 1524).
