---
guideline: 131
title: Log through `nros_log`, never Rust `std` stdio, in a `no_std` crate
category: B
status: active
source: []
gate:
- no-std-stdio
nets: []
incidents:
- 589
since: 2026-12
---

# GL-0131 — Log through `nros_log`, never Rust `std` stdio, in a `no_std` crate

## Rule

A `#![no_std]` crate logs through `nros_log`
(`log_error!(nros_log::get_logger("<crate>"), …)`), never `std::println!` or
`eprintln!`, and the call site is not gated on the platform.

## Why

On a Zephyr native_sim image a Rust std stdio write recurses through
`zvfs_write` until the stack dies with no message, so a diagnostic makes an error
path less informative (issue 0589).

## How to apply

C `printf` is safe there (picolibc's console hook). A bare `println!` in a
`#![no_std]` crate is a board's own console macro, not this hazard.
