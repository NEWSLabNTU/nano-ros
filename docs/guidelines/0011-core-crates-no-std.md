---
guideline: 11
title: Core crates stay `no_std`
category: B
legacy:
- B5
status: active
source: []
gate:
- no-std-stdio
nets:
- git grep -n 'use std::' -- 'packages/core/*.rs' 'packages/api/*.rs' ':!*/generated/*'
incidents:
- 589
since: 2026-12
---

# GL-0011 — Core crates stay `no_std`

## Rule

Crates meant for embedded targets compile `no_std`, gate `std` behind a
feature, and add no new `std::` use; `std` is being removed from the core
crates.

## Why

ARCHITECTURE §2 and phase-359: the core runs where there is no `std`. A
new `std::` there is a regression on every embedded target.

## How to apply

`std::`-qualified stdio in a `#![no_std]` crate is gated separately
(`no-std-stdio`, issue 0589). Pulling `alloc` where a stack value would do is
a finding too.
