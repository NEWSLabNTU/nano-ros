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
(`file(RELATIVE_PATH)`).

## Why

An absolute path ties the output to one checkout (214.B). A CMake file that
walks up to the repository root is GL-0044.
