---
guideline: 74
title: A tool is found once, by one `find_program` that searches
category: A
status: active
source: []
gate:
- cmake-find-program-shadowed
nets: []
incidents:
- 726
since: 2026-12
---

# GL-0074 — A tool is found once, by one `find_program` that searches

## Rule

A tool is found once, by one `find_program`, not by a lookup in each file
that needs it. Its fallback locations (such as `~/.nros/bin`) go in `PATHS`,
searched after the environment PATH, never in `HINTS`. The variable is not
defined before the call, because `find_program` is a no-op on a variable that
already has a value.

## Why

`HINTS` are searched before PATH, so a stale provisioned binary shadowed
the in-tree CLI that `activate.sh` wired (a June-era `nros` turned every
`nros_system_generate` west fixture red). The "initialise, then search"
spelling never searches: three sites paired it with a quiet fallback, so none
failed loudly (issue 0726). Scattered lookups find different tools in different
files.
