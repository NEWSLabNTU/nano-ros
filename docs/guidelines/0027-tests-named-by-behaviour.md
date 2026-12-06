---
guideline: 27
title: Tests and test files are named by behaviour, never by phase
category: E
legacy:
- E3
- E9
status: active
source: []
gate: convention
nets:
- git grep -nE 'fn [a-z_]*phase[0-9]' -- packages
incidents: []
since: 2026-12
---

# GL-0027 — Tests and test files are named by behaviour, never by phase

## Rule

A test function or test file is named for the behaviour it checks, never
for the phase or wave that added it (`phase212_n9_…`, `w1d_*`, `phase_*`).

## Why

A phase name says nothing about what failed, and the phase is archived
long before the test is.

## How to apply

Absorbs GL-0034 (retired), which covered file names.
