---
id: 3049
title: "A Rust image on an out-of-tree Zephyr board gets the wrong entry shape and fails to compile"
status: resolved
type: bug
severity: medium
area: [cli, boards, zephyr, macros]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/out-of-tree-board-zephyr"
---

## What happens

An out-of-tree board descriptor (`NROS_EXTRA_BOARD_PATH`, the book's
add-a-board route) with `platform = "zephyr"` and `entry_kind =
"zephyr-staticlib"`, copied from the in-tree `nucleo-f767zi-zephyr`
descriptor, cannot build the Rust talker template. Measured by NXP 175, main
79cc597954, board key `mr-canhubk3-zephyr`:

```text
error[E0277]: the trait bound `ZephyrBoard: nros::__macro_support::nros_platform::BoardEntry` is not satisfied
  at nros::main!(launch = "talker_node_bringup")
```

The C++ template on the same descriptor builds and runs.

## Cause (as reported, not yet reproduced here)

`nros::main!` picks the Zephyr entry shape in `try_framework_for`
(nros-macros `main_macro.rs`) only for an in-tree key in `BOARD_KEYS` or for
`NROS_BOARD_FRAMEWORK`. An out-of-tree board is neither, so it gets the
owned-spin shape, which needs a `BoardEntry` the Zephyr board does not have.
The descriptor's `platform = "zephyr"` does not select it, and `zephyr` is
not a valid value of the descriptor's `frameworks` key.

## Direction

The entry shape is the descriptor's answer (its `platform` / `entry_kind`),
reached the same way for an in-tree and an out-of-tree board, never from a
list of in-tree keys.

## Acceptance

`nros new talker --board <an out-of-tree Zephyr board> --template talker`
(Rust) builds.

## Fix

`nros::main!` took the board's RTOS family from the in-tree key table at
four sites: the entry shape, the sched-task sub-table, the spawned-stack
check and the task memory. All four now take it from the image's
descriptor `platform` (`DescriptorBoot.platform`, through
`nros_entry_lower::family_for_platform`), with the key table as the
fallback. The CLI's `PlatformKind::board_family` delegates to the same
mapping, so the CLI and the macro answer one way.

Measured on host 241 with a copy of the Nucleo-F767ZI descriptor renamed
off the in-tree key list: the key-only rule reproduces this error, and with
the fix the Rust talker builds. Tests: every in-tree descriptor's platform
gives the family its keys have; an out-of-tree Zephyr descriptor gets the
Zephyr shape and sub-table (and fails when the descriptor is ignored).
