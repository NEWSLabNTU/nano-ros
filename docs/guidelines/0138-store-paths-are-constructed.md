---
guideline: 138
title: SDK store paths are constructed from the pin, never enumerated
category: F
status: active
source: []
gate:
- sdk-store-not-enumerated
- cmake-find-program-shadowed
nets: []
incidents:
- 500
- 1546
- 726
since: 2026-12
---

# GL-0138 — SDK store paths are constructed from the pin, never enumerated

## Rule

A path into the SDK store is constructed as `<store>/<tool>/<pin>` from
`nros-sdk-index.toml`, never found by listing the store. The tool version a
configure used is read from its own printed line, never inferred from having
run the installer.

## Why

The store accumulates and is shared between checkouts, so listing it finds
a stale or a sibling's pin: a stale Corrosion shadowed the one just installed
(issues 0500, 1546).

## How to apply

Read the host configure's `nano-ros: Corrosion <ver> via <origin>` line.
Corrosion below 0.6.0 shares one `cargo/build` across roots, so `mixed` cannot
link.
