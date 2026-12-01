---
guideline: 3
title: Test a maybe-unset CMake variable for truth, not `STREQUAL ""`
category: A
legacy:
- A2
status: active
source: []
gate: convention
nets:
- git grep -n 'STREQUAL ""' -- cmake zephyr/cmake
incidents: []
since: 2026-12
---

# GL-0003 — Test a maybe-unset CMake variable for truth, not `STREQUAL ""`

## Rule

A variable that may be unset is tested with `if(X)`, not
`X STREQUAL ""`.

## Why

An omitted `cmake_parse_arguments` one-value keyword leaves the variable
UNSET, and `X STREQUAL ""` then compares the literal name, so the branch fires
wrong (cf. 246.3).
