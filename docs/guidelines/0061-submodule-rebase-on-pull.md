---
guideline: 61
title: Rebase local submodule work when a pull moves its pointer
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0061 — Rebase local submodule work when a pull moves its pointer

Superseded by GL-0098 once the CLAUDE.md link moves; it is retired to
`archived/` in the commit after that.

## Rule

When a superproject pull advances a submodule pointer and the submodule
has local work: enter it, fetch, rebase the local work onto upstream, check out
the expected commit and record it in the parent. Never leave a submodule at an
older commit than the remote.

## Why

A submodule pointer that moves backward silently un-ships upstream fixes
(a Zephyr `socklen_t` fix was rewound on 2026-08-15 inside an unrelated
commit).
