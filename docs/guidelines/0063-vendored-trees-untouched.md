---
guideline: 63
title: Vendored trees and build output are not edited
category: G
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0063 — Vendored trees and build output are not edited

## Rule

`third-party/` and build output are not edited, formatted or regenerated
unless the task requires it, and existing worktree changes are preserved.

## Why

A local edit to a vendored tree is lost on the next pin bump, and a
formatter run over it produces a diff nobody can upstream. Generated code is
GL-0017; a submodule's own checkout state is GL-0041.
