---
guideline: 150
title: Every cargo command CMake emits passes `--target`, host included
category: A
status: active
source: []
gate:
- cargo-target-spelling
nets: []
incidents: []
since: 2026-12
---

# GL-0150 — Every cargo command CMake emits passes `--target`, host included

## Rule

Every cargo command CMake emits passes `--target`, the host triple
included, resolved with `_nros_resolve_rust_target()`, never
`Rust_CARGO_TARGET` directly.

## Why

`--target <host>` and no `--target` are different `-C metadata` identities
that share nothing, not even sccache entries (0 hits, 62 misses). Corrosion
hardcodes the flag. `Rust_CARGO_TARGET` does not cross `add_subdirectory()`.
