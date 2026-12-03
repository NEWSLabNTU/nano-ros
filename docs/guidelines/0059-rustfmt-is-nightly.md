---
guideline: 59
title: Format Rust with nightly `rustfmt`
category: B
status: active
source: []
gate:
- excluded-fmt
nets: []
incidents: []
since: 2026-12
---

# GL-0059 — Format Rust with nightly `rustfmt`

## Rule

Rust is formatted with `cargo +nightly fmt` (or `just format`), never the
stable `rustfmt`.

## Why

`rustfmt.toml` enables nightly-only options; stable produces different
output, and the format gate disagrees with it.
