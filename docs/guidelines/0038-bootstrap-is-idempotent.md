---
guideline: 38
title: Bootstrap is idempotent and never uses `sudo`
category: F
legacy:
- F2
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0038 — Bootstrap is idempotent and never uses `sudo`

## Rule

`source ./activate.sh` plus `just doctor` is the bootstrap contract.
Provisioning is idempotent, and a missing prerequisite fails clearly with an
instruction; nothing runs `sudo`.

## Why

A bootstrap that half-succeeds or escalates privileges silently is
unrecoverable for a new contributor.
