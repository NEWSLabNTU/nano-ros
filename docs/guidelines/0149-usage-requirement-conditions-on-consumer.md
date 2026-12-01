---
guideline: 149
title: A propagated usage requirement's condition is a property of the consumer
category: A
status: active
source: []
gate:
- runtime-umbrella-link-sites
nets: []
incidents:
- 425
- 1467
since: 2026-12
---

# GL-0149 — A propagated usage requirement's condition is a property of the consumer

## Rule

A PUBLIC or INTERFACE link condition is a property of the consumer
(`nros_link_runtime_umbrella`, a genex on the head target), never of what the
build tree defines. PRIVATE stays a literal name.

## Why

`if(TARGET NanoRos::NanoRosCpp)` is always true in a tree that adds the
checkout, which put a second archive of the C ABI on a Rust staticlib's line: 228
duplicate symbols (issues 0425, 1467).
