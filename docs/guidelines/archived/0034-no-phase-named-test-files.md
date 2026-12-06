---
guideline: 34
title: Test files are not named for a phase or wave
category: E
legacy:
- E9
status: retired
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0034 — Test files are not named for a phase or wave

Superseded by GL-0027 (file names) and GL-0030 (the file count).

## Rule

A test file is named for what it covers, never for a phase or wave
(`w1d_*`, `phase_*`), and the test-file count grows only with new matrix
cells.

## Why

Micro-test files multiply without adding coverage. GL-0027 covers
function names; this covers files.

## How to apply

Record the `nros-tests/tests/` file count in each findings log; an upward
trend with no new matrix cells is a finding.
