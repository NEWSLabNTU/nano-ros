---
guideline: 14
title: Debug output is behind a log level
category: B
legacy:
- B7
status: active
source: []
gate: convention
nets:
- git grep -nE 'eprintln!|println!|dbg!|printf\(|fprintf\(stderr' -- 'packages/*/src/*' ':!packages/testing/**' ':!packages/cli/**' ':!*/generated/*'
incidents: []
since: 2026-12
---

# GL-0014 — Debug output is behind a log level

## Rule

`printf`, `eprintln!`, `println!`, `dbg!` and `LOG_*` in runtime code
fire only behind a log level, a Kconfig symbol, the `log` macros or a debug
feature.

## Why

Unconditional output is noise on the hot path and bloats the binary.

## How to apply

Each net hit is a finding only if it is not level-gated. In a `no_std`
crate, logging goes through `nros_log` (GL-0131).
