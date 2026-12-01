---
guideline: 116
title: A per-build config header is read from cargo's `$OUT_DIR`
category: C
status: active
source: []
gate:
- config-fallback-macros
nets: []
incidents:
- 1824
- 834
since: 2026-12
---

# GL-0116 — A per-build config header is read from cargo's `$OUT_DIR`

## Rule

A per-build config header is read from the build's own `$OUT_DIR`: a cargo
dependent through `DEP_NROS_{C,CPP}_CONFIG_INCLUDE`, a non-cargo consumer through
`scripts/build/cargo-out-dir-headers.py` and `nros locate artifact`. Never a flat
copy shared between builds.

## Why

A shared copy is taken from whichever build wrote last (issue 1824), and
its stamp was issue 0834's absorbing state.

## How to apply

NuttX compiles against the per-build headers through the `links` channels; the
committed snapshot is for buildless checks only, reached under
`NROS_CONFIG_BUILDLESS`, which no build defines.
