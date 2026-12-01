---
guideline: 8
title: FFI types are `#[repr(C)]`, and symbols are defined once
category: B
legacy:
- B2
status: active
source: []
gate:
- ffi-struct-mirrors
- platform-abi-mirror
- board-abi-mirror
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

## How to apply

A struct mirrored by hand on the other side drifts when a field is appended
(QoS `tx_express` and `callback_group` did, three times): a mirror-only unit
passes a shorter struct by value and the tail field is garbage.
`ffi-struct-mirrors` and the cross-include unit in `check-c` catch it. Include
order is one-way: `nros_cpp_ffi.h` before `component.h`.

The function side is gated too: the platform and board seams are free
symbols, so each hand-written `extern "C"` declaration is compared positionally
with `generated.rs` (`platform-abi-mirror`, `board-abi-mirror`, issue 1208). A
symbol absent from `generated.rs` needs an `out_of_surface` entry with a
reason.
