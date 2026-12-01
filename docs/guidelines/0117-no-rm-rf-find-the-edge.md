---
guideline: 117
title: Don't wipe a build to fix it; find the missing edge
category: A
status: active
source: []
gate:
- reconfigure-stale
nets: []
incidents:
- 475
- 882
- 1406
since: 2026-12
---

# GL-0117 — Don't wipe a build to fix it; find the missing edge

## Rule

When an incremental build produces a wrong artifact, find the missing
dependency edge (`ninja -t query`, touch the input, read the `.d` and
`build.ninja` edge) instead of `rm -rf` and rebuild. When a generated build file
is the problem, re-configure (`cmake <dir>`, `just reconfigure-stale`), don't
wipe.

## Why

A wipe destroys the only reproduction and proves only that a full build
works. Issue 0475's fix was a `LINK_DEPENDS` edge, not a wipe.

## How to apply

The one exemption is a build that cannot converge: a core-crate or
`repr(C)` change mixing objects from before and after an append (GL-0080). If you
wiped and it worked, you have a lead, not a diagnosis. "Does it load" and "will
it build" are different questions (issue 1406).
