---
guideline: 64
title: After cloning, activate the environment
category: F
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0064 — After cloning, activate the environment

## Rule

After cloning, run one of `direnv allow`, `source ./activate.sh` or `source
./activate.fish` before building. The activate files are the source of the
environment and PATH.

## Why

Without them `zpico-sys/build.rs` panics with `FREERTOS_PORT not set`, and
the in-tree CLI is not on PATH.
