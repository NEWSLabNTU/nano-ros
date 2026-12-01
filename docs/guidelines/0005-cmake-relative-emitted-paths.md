---
guideline: 5
title: Emitted CMake paths are relative
category: A
legacy:
- A4
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0005 — Emitted CMake paths are relative

## Rule

A path CMake writes into a generated file is relative
(`file(RELATIVE_PATH)`), and no CMake file walks up to the repository root.

## Why

An absolute or walked-up path ties the output to one checkout (214.B). The
package half of this is GL-0044.
