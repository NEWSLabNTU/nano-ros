---
guideline: 144
title: The C ABI headers are the source; Rust bindings are regenerated
category: C
status: active
source:
- rfc-0054
gate:
- abi-bindings
nets: []
incidents:
- 1211
- 1464
since: 2026-12
---

# GL-0144 — The C ABI headers are the source; Rust bindings are regenerated

## Rule

The RMW, platform and board C headers are the source of truth. After a
header edit, run `scripts/gen-abi-bindings.sh` (the pinned bindgen) and commit
both.

## Why

Rust consumes the committed bindings; a hand edit or a stale output is a
silent ABI split (RFC-0054). That `generated.rs` is never hand-edited is
GL-0017. Until issue 1464 no CI image had bindgen, so the
staleness gate had never run.

## How to apply

Vtable slots are `Option<fn>` (C nullability), and generated code holds no
layout tests (host 64-bit literals break 32-bit targets). Read the nightly
channel from `tools/rust-toolchain.toml`; a bare `+nightly` downloads an unpinned
one.
