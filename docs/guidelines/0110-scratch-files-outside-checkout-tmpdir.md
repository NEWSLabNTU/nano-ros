---
guideline: 110
title: Scratch files go in the project's `tmp/`
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 1524
since: 2026-12
---

# GL-0110 — Scratch files go in the project's `tmp/`

## Rule

Files you write for scratch go in `$project/tmp/` (gitignored), written with
Write/Edit rather than a heredoc. Delete the files you made, never the
directory.

## Why

`tmp/` is gitignored for new files but holds tracked recipes, so `rm -rf
tmp` deletes committed files, and has (issue 1524).

## How to apply

A scratch repository or `TMPDIR` is GL-0157; a one-shot script that is kept
is GL-0158.
