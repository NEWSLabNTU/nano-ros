---
guideline: 105
title: A workspace feature is a node package; a configuration is a fixture axis
category: J
status: active
source:
- rfc-0066
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0105 — A workspace feature is a node package; a configuration is a fixture axis

## Rule

In the workspace examples, a feature is a node package and a configuration
is a `fixtures.toml` axis, never a new directory.

## Why

RFC-0066 retired the themed `ws-*` directories; a new one reintroduces a
copy per variant.

## How to apply

Feature demos live as node packages in `workspaces/features/`; RMW and
feature-set variants are rows over `workspaces/{rust,c,cpp,mixed}`. Naming rules
are in `docs/development/example-workspace-layout.md`.
