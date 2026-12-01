---
guideline: 154
title: The CLI freshness closure is generated, not walked
category: F
status: active
source: []
gate:
- cli-source-dirs
- stale-cli-attribution
nets: []
incidents:
- 627
- 1018
since: 2026-12
---

# GL-0154 — The CLI freshness closure is generated, not walked

## Rule

`packages/cli/cli-source-dirs.txt`, the in-repo directories the `nros`
binary compiles outside `packages/cli`, is regenerated with
`scripts/gen-cli-source-dirs.py` after a CLI dependency change, never edited by
hand or replaced by a `path =` walk. A stale-CLI refusal attributes each input
separately.

## Why

A textual walk was wrong both ways at once (23 directories where cargo
resolves 8): blind to `workspace = true` and to `optional = true` (issue 0627).
Inferring which input moved told a contributor the wrong cause (issue 1018).
