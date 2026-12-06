---
guideline: 58
title: Before every push or ready, run `just ci quick` green
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0058 — Before every push or ready, run `just ci quick` green

## Rule

Before every push, and before a pull request goes ready, run `just format`
and then `just ci quick`, and get it green. Ready also needs hosted CI green at
the head.

## Why

CI stops at its first failing step, so a red found remotely costs a round
trip per failure, and a red in the merge queue ejects every entry behind it.

## How to apply

Which tier `just ci quick` runs is GL-0159. A toolchain bump can surface
pre-existing lints; fix them locally.
