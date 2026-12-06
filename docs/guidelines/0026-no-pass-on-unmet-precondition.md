---
guideline: 26
title: A test never passes because a precondition is unmet
category: E
legacy:
- E2
status: active
source: []
gate:
- no-vacuous-tests
nets: []
incidents:
- 1758
since: 2026-12
---

# GL-0026 — A test never passes because a precondition is unmet

## Rule

A test whose precondition is missing fails (`assert!`, `bail!`,
`nros_tests::unmet!`); it never prints and returns. The only skip is
`lane_skip!`, decided from the lane's declared scope before any probe.

## Why

A print-and-return reports PASS on exactly the host it should have warned
about (issue 1758).

## How to apply

`no-vacuous-tests` catches a body whose only effects are prints, and the
skip budget (`_check-skip-budget`) catches a non-lane skip. Read for what both
miss: an early return after a probe that is not a print. The scope chain
that decides what runs is GL-0036.
