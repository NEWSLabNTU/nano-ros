---
guideline: 39
title: Setup docs match what the scripts do
category: F
legacy:
- F3
status: active
source:
- rfc-0014
gate: convention
nets: []
incidents:
- 204
since: 2026-12
---

# GL-0039 — Setup docs match what the scripts do

## Rule

Every command, environment variable and package the book's setup pages
name still exists and matches `activate.sh`, `activate.fish`, the justfile
setup recipes, `nros-sdk-index.toml` and RFC-0014; every required step is
documented.

## Why

A reader copies these pages; one stale line is a failed install.

## How to apply

The static half is a read. A real clean-system run is the probe suite
(issue 0204).
