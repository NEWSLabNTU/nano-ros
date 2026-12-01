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
directories.

## Why

Each of those rewrites source mtimes, so every prebuilt fixture reads
stale; an incremental build mixes objects from before and after a struct
append. Fixture families left unrebuilt "pass" on museum binaries, so trust
only a fresh full sweep.
