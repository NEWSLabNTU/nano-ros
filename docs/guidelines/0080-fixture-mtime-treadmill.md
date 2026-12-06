---
guideline: 80
title: Rebase once, rebuild, then test without pulling
category: E
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0080 — Rebase once, rebuild, then test without pulling

## Rule

After a pull, a rebase, a `git stash` or a `just format`, rebuild the
affected fixtures before testing, and do not pull again until the tests are
read. After a core-crate or `repr(C)` struct change, wipe the workspace build
directories: that is one of GL-0117's two sanctioned wipes.

## Why

Each of those rewrites source mtimes, so every prebuilt fixture reads
stale; an incremental build mixes objects from before and after a struct
append. Fixture families left unrebuilt "pass" on museum binaries, so trust
only a fresh full sweep.

## How to apply

Order matters: rebuild the in-tree CLI first (`just setup-cli`), then the
fixtures, because fixtures key on the CLI's source stamp (issue 0466). Run `just
format` before building fixtures. A CLI rebuild also stales every workspace
fixture. `just check tier-preconditions` reports every unmet precondition at
once.
