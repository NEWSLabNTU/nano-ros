---
guideline: 53
title: One fact, one source, derived everywhere else
category: I
legacy:
- I4
status: active
source: []
gate:
- fixture-row-readers
- fixture-row-rmw
nets: []
incidents:
- 42
since: 2026-12
---

# GL-0053 — One fact, one source, derived everywhere else

## Rule

A fact (a capability, a domain id, a Zephyr line, a board property) is
configured in one place and derived everywhere else.

## Why

Issue 0042: capability macros were stated across about ten sites, and
they drifted.
