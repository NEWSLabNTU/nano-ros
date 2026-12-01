---
guideline: 9
title: No `unwrap`, `expect` or `panic!` on embedded runtime paths
category: B
legacy:
- B3
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0009 — No `unwrap`, `expect` or `panic!` on embedded runtime paths

## Rule

Runtime code on an embedded path does not `unwrap()`, `expect()` or
`panic!`; it returns an error the caller can handle.

## Why

A panic on a microcontroller is a reset with no message.
