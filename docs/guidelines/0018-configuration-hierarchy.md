---
guideline: 18
title: Configuration resolves through RFC-0049's hierarchy
category: C
legacy:
- C4
status: active
source:
- rfc-0049
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0018 — Configuration resolves through RFC-0049's hierarchy

## Rule

Platform, board and application configuration resolve through the
RFC-0049 hierarchy: no fact at the wrong layer, no bypass of the resolution
order, no new configuration channel beside it.

## Why

Board data hard-coded in platform code, or app knobs baked into board
files, cannot be overridden where they belong.

## How to apply

Check `cmake/board/`, `packages/boards/*/config/`, `config/`, and
per-example `config.toml` handling.
