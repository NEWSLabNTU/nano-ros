---
guideline: 71
title: Never clang-format `cmake/templates/`
category: A
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0071 — Never clang-format `cmake/templates/`

## Rule

`cmake/templates/*` is never run through clang-format.

## Why

Reflow splits `@VAR@` `configure_file` tokens, and the generated unit then
fails with "stray '@'".

## How to apply

`.clang-format-ignore` guards the directory; keep it listed there.
