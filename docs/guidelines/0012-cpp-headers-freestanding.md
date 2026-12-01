---
guideline: 12
title: C and C++ headers stay freestanding-compatible
category: B
legacy:
- B5
status: active
source: []
gate:
- cpp-freestanding-includes
nets: []
incidents:
- 112
- 1240
since: 2026-12
---

# GL-0012 — C and C++ headers stay freestanding-compatible

## Rule

Headers that embedded builds compile use no heap or libc call, no
exceptions or RTTI. A hosted-only include (`<string>`, `<vector>`, …) is
guarded by both probes, in the one spelling
`#if defined(NROS_CPP_STD) || (defined(__STDC_HOSTED__) && __STDC_HOSTED__ && __has_include(<hdr>))`.

## Why

`__STDC_HOSTED__` alone misses `-nostdinc++` (0112); `__has_include` alone
opens a freestanding libstdc++'s `#error` (1240); `NROS_CPP_STD` alone removes
the surface everywhere, because nothing that ships defines it.
