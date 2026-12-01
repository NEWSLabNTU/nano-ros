---
guideline: 130
title: rustdoc runs with warnings denied, over both scopes
category: B
status: active
source: []
gate:
- rustdoc-links
- rustdoc-workspace
nets: []
incidents:
- 1116
since: 2026-12
---

# GL-0130 — rustdoc runs with warnings denied, over both scopes

## Rule

rustdoc runs with `RUSTDOCFLAGS=-D warnings` over both scopes: the deployed
crates (`rustdoc-links`) and every other workspace member (`rustdoc-workspace`).

## Why

`cargo doc` exits 0 over a warning, and a workspace-level deny reaches only
the crates that opted in (issue 1116).
