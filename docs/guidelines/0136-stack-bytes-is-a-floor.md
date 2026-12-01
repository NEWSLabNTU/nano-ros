---
guideline: 136
title: A task's `stack_bytes` is a floor the port raises
category: B
status: active
source: []
gate: convention
nets: []
incidents:
- 667
since: 2026-12
---

# GL-0136 — A task's `stack_bytes` is a floor the port raises

## Rule

A port treats a requested task `stack_bytes` as a floor: it raises a value
below its minimum to the minimum, never refuses it and never forwards it
unchecked.

## Why

Minimums differ per port and, on POSIX, per architecture (16 KiB on x86_64
glibc, 128 KiB on aarch64), so no portable caller can name a legal number.
Refusing killed `Executor::signal_fd()` on every Linux host for two phases (issue
0667).
