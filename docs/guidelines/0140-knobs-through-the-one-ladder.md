---
guideline: 140
title: A knob is read through the one ladder, and its spellings are one registry row
category: C
status: active
source:
- rfc-0103
- rfc-0140
gate:
- config-reads-through-registry
- hand-kept-config-lists
- knob-registry
- knob-single-reader
- knob-readers
nets: []
incidents:
- 460
- 1504
- 1505
since: 2026-12
---

# GL-0140 — A knob is read through the one ladder, and its spellings are one registry row

## Rule

A knob is resolved through the one ladder (`nros_zephyr_build::knob("<ENV>")`
and its rungs), and every spelling of it (canonical, deprecated, Kconfig symbol,
TOML key) is one row of `packages/tooling/nros-zephyr-build/knobs.toml`,
regenerated with `scripts/gen-knob-registry.py`.

## Why

`set(ENV{…})` reaches the C lane and not the Rust one, so every Zephyr Rust
image compiled crate defaults whatever Kconfig said, and the halves split the ABI
(issue 0460). A knob read through a rival composition is the same bug (issue
1504).
