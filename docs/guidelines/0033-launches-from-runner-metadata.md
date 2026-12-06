---
guideline: 33
title: Runtime launches come from the framework's runner metadata
category: E
legacy:
- E9
status: active
source:
- rfc-0065
gate:
- qemu-one-ladder
nets: []
incidents:
- 1525
since: 2026-12
---

# GL-0033 — Runtime launches come from the framework's runner metadata

## Rule

A runtime launch derives from the RTOS framework's runner metadata
(Zephyr `runners.yaml`, board-crate runner fields) with prebuilt artifacts.
A hand-rolled emulator command outside the `qemu.rs` interpreter carries a
sanctioned-bypass doc comment.

## Why

A hand-written launch drifts from how the framework runs the board.

## How to apply

RFC-0065 D3 retired the ESP-IDF road (issue 1525); `flasher_args.json`
is for the dormant esp32 lane only.
