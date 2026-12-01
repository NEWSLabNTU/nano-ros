---
guideline: 93
title: A backend's test suite runs in a `check-*` lane
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 319
since: 2026-12
---

# GL-0093 — A backend's test suite runs in a `check-*` lane

## Rule

A backend's own test suite belongs in a `check-*` lane that a tier runs,
never as a named step on the `ci` line alone.

## Why

The Cyclone suite was a named `ci` step; `just check` never ran it, and a
red sat on main for two days (issue 0319).
