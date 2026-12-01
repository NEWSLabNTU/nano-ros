---
guideline: 73
title: A CMake module that captures its own directory uses `CACHE INTERNAL`
category: A
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0073 — A CMake module that captures its own directory uses `CACHE INTERNAL`

## Rule

A CMake module that captures its own directory for later template lookups
(`set(_X_DIR "${CMAKE_CURRENT_LIST_DIR}")`) stores it `CACHE INTERNAL`, as
`_NROS_ENTRY_DIR` does.

## Why

An `include()` inside a function scope keeps only the included file's
function and macro definitions; its normal variables are dropped when the frame
pops. 287-W6: every FreeRTOS workspace member failed `configure_file` because
`_NROS_NODE_REGISTER_DIR` was a normal variable; posix never touched the
templates, which hid it for months.
