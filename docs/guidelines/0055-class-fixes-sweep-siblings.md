---
guideline: 55
title: A class fix sweeps every site
category: I
legacy:
- I6
status: active
source: []
gate:
- interface-file-lists
- record-jitter-through-helper
- semihosting-traps
nets: []
incidents:
- 88
- 114
- 122
- 123
- 245
- 268
- 326
- 328
since: 2026-12
---

# GL-0055 — A class fix sweeps every site

## Rule

A fix for a grep-able defect class sweeps every sibling site, and the
commit message carries the sweep command so the next person can re-run it.

## Why

Confirmed instances: the sizes-header mirror lineage
(0088→0114→0122→0123→0245→0268), #282 fixing 1 of 6 Zephyr guards (→ #326),
#222 fixing 4 of ~34 fixture resolvers (→ #328).

## How to apply

For each issue resolved since the last audit, re-run its characteristic
grep and compare the hit count at the fix commit against HEAD. The gate half
of this is category K. The fix itself goes through one shared helper
(GL-0050).

When the class has a grep-able shape, a gate refuses it outside that helper,
allowlisted by function: `record-jitter-through-helper` holds every read of a
callback record's release jitter to the one helper (#6786). `semihosting-traps`
keeps semihosting traps out of shared code, which reports through
`nros_platform_log_write` (#6854).
