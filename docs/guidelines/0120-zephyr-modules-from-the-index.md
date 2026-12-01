---
guideline: 120
title: Zephyr modules are edited in the index; the west manifests mirror it
category: F
status: active
source: []
gate:
- zephyr-module-allowlist
nets: []
incidents:
- 1275
- 1282
since: 2026-12
---

# GL-0120 — Zephyr modules are edited in the index; the west manifests mirror it

## Rule

A Zephyr module is added or removed in `nros-sdk-index.toml`'s
`[zephyr_module.*]`, then mirrored into the committed west manifests. A module
change is accepted on a build, not on a grep.

## Why

The manifests are derived from the index (issues 1275/1282). A source grep
finds no consumer for a module sysbuild still resolves (`mcuboot`).

## How to apply

`west update` never prunes, so removing a module reclaims nothing in an
existing workspace. To test against another topdir, `cp -al` rather than
symlink `zephyr`: Zephyr resolves the topdir from ZEPHYR_BASE's real path.
