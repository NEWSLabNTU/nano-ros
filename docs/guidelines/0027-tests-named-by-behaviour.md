---
guideline: 27
title: Tests are named by behaviour, never by phase
category: E
legacy:
- E3
status: active
source: []
gate: convention
nets:
- git grep -nE 'fn [a-z_]*phase[0-9]' -- packages
incidents: []
since: 2026-12
---

# GL-0027 — Tests are named by behaviour, never by phase

## Rule

A test function is named for the behaviour it checks, never for the
phase or wave that added it (`phase212_n9_…`).

## Why

A phase name says nothing about what failed, and the phase is archived
long before the test is.
