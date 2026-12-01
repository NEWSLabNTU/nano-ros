---
guideline: 8
title: FFI types are `#[repr(C)]`, and symbols are defined once
category: B
legacy:
- B2
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0008 — FFI types are `#[repr(C)]`, and symbols are defined once

## Rule

Every type crossing the FFI boundary is `#[repr(C)]`, the cbindgen
config is current, and no `#[no_mangle]` symbol is defined twice.

## Why

A layout the other side does not expect corrupts silently; a duplicate
symbol is the E0428 class.
