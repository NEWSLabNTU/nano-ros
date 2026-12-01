---
guideline: 7
title: Every `unsafe` block has a `// SAFETY:` rationale
category: B
legacy:
- B1
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0007 — Every `unsafe` block has a `// SAFETY:` rationale

## Rule

Every `unsafe {}` block carries a `// SAFETY:` comment saying why it is
sound, and uses the edition-2024 forms (`unsafe extern`,
`#[unsafe(no_mangle)]`).

## Why

An unsafe block with no stated invariant cannot be reviewed or kept sound
when its surroundings change.

## How to apply

Detect with the compiler, not a grep (every `unsafe {` is 4,500+ lines):
`cargo clippy --workspace -- -W clippy::undocumented_unsafe_blocks`, and read
its new sites since the audit's baseline.
