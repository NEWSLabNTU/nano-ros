---
guideline: 49
title: The book matches the current CLI and API
category: H
legacy:
- H3
status: active
source: []
gate:
- config-reference
- guarantees-page
nets: []
incidents: []
since: 2026-12
---

# GL-0049 — The book matches the current CLI and API

## Rule

The book's commands and API references match the current CLI and API
surface.

## Why

A reader copies the book; a stale line is a failed step.

## How to apply

The probes (`just probe <track>`) replay what can be replayed; the rest is
a read.
