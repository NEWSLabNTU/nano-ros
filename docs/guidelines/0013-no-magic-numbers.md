---
guideline: 13
title: No magic numbers
category: B
legacy:
- B6
status: active
source: []
gate: convention
nets:
- git grep -nE '\[[0-9]{2,}\]|= ?[0-9]{3,}' -- 'packages/*.rs' 'packages/*.c' 'packages/*.h' ':!*/generated/*'
incidents: []
since: 2026-12
---

# GL-0013 — No magic numbers

## Rule

Every literal with semantic meaning (a stack size, a buffer length, a
retry count, a delay, a port) is a named constant sourced from Kconfig, board
metadata or a config knob.

## Why

A bare `char buf[128]` cannot be tuned per board and drifts from the value
it was meant to match.
