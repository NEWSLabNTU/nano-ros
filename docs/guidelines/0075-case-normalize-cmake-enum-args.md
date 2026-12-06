---
guideline: 75
title: Case-normalize enum-like CMake arguments first
category: A
status: active
source:
- rfc-0130
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0075 — Case-normalize enum-like CMake arguments first

## Rule

A CMake function taking an enum-like argument normalizes its case at the
top (`string(TOUPPER …)`) before comparing it.

## Why

The ament verbs (RFC-0130 D1, carried from the superseded RFC-0048) pass
inferred values in lower case (`cpp`), and a
case-sensitive `STREQUAL "CPP"` chain silently takes the wrong branch (287-W6:
the Zephyr interface generator emitted C bindings for a C++ leaf).
