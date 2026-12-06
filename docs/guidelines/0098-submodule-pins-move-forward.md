---
guideline: 98
title: A submodule pin moves forward only
category: L
status: active
source: []
gate:
- submodule-pins
nets: []
incidents:
- 1043
since: 2026-12
---

# GL-0098 — A submodule pin moves forward only

## Rule

A submodule pin only moves forward, to a descendant of the current pin. A
deliberate rollback sets `NROS_ALLOW_SUBMODULE_REWIND=1` and says why. When a
pull moves a pointer under local submodule work, rebase that work onto the
superproject's recorded pointer; never leave the submodule behind it.

## Why

A rewind silently un-ships what the skipped commits fixed, and two hex
strings in a diff cannot be ordered by eye: on 2026-08-15 a commit about issue
renumbering moved zenoh-pico back over a Zephyr build fix, unnoticed for seven
hours.

## How to apply

When a pull advances a pointer and the submodule has local work: enter it,
fetch, rebase the local work onto the superproject's recorded pointer, check
out the result and record it in the parent. A submodule behind the recorded
pointer with no local work is fixed with `git submodule update <path>`.

`submodule-pins` and the pre-push hook enforce it (the hook because a rewind
is usually inherited from a rebase). The gate reports NOT VERIFIED where it has
no object store (issue 1043). `just setup-hooks` sets the git builtins that show
a rewind (`diff.submodule=log`, `status.submoduleSummary`,
`push.recurseSubmodules=check`).

Absorbs GL-0061, which retires once the CLAUDE.md link to it moves.
