---
guideline: 53
title: One fact, one source, derived everywhere else
category: I
legacy:
- I4
status: active
source: []
gate:
- codegen-search-path
- fixture-row-readers
- fixture-row-rmw
- guideline-restated
- interface-search-path-readers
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

## How to apply

A project rule is a fact too: it lives in its guideline, and any other document
links the guideline or names its `GL-` id instead of restating the rule
(`guideline-restated`, RFC-0147 D7.4).
