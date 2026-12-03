---
id: 3099
title: "`nros build` takes the Zephyr line from `$NROS_ZEPHYR_VERSION` alone, so a board that builds only on 4.4 resolves the 3.7 workspace"
status: resolved
resolved: 2026-12-03
resolved_in: "the board's `[board.zephyr] lines` decide the line; an env line the board does not list is refused (cmd/build.rs `board_zephyr_line`)"
type: bug
area: [cli, zephyr]
severity: medium
found: 2026-12-03
---

## What happened

Building an out-of-tree XIAO RP2350 board whose descriptor states
`[board.zephyr] lines = ["4.4"]`, at main 5be2f20263:

1. With no workspace named, `nros configure` (and `nros build`) resolved the
   Zephyr tree on the line `$NROS_ZEPHYR_VERSION` names, default `3.7`
   (`zephyr_line()` / `zephyr_base()` in `nros-cli-core` `cmd/build.rs`). The
   board's `lines` took no part. So the store's 3.7 workspace was picked, and
   the build directory that `nros build --zephyr-workspace <4.4 workspace>`
   had made was then refused: "configured against a different Zephyr tree".
   Exporting `NROS_ZEPHYR_WORKSPACE` was the workaround.
2. The same root: the missing-Rust-target remedy for that board
   (`nros setup board ... --zephyr-workspace <ws>`) named the 3.7 workspace,
   a tree the board does not build on.

`lines` was read only by the fixture build and the test lane (issue 2804),
never by the command that resolves the workspace.

## Fix

- The board's `lines` decide the line. `$NROS_ZEPHYR_VERSION` picks among
  them; unset, the default line (`3.7`) is taken when the board lists it,
  else the first line the board lists. A board that lists no lines keeps the
  env-only rule.
- An `$NROS_ZEPHYR_VERSION` naming a line the board does not list is refused
  at planning, naming the variable, the board and its lines.
- The runtime remedy names the resolved workspace, and with no tree found,
  the store's workspace for the board's line (where `nros setup board`
  installs it). The "no Zephyr found" message names the resolved line.

Acceptance: unit tests over the line rule, and an out-of-tree board
declaring only 4.4 resolving the store's 4.4 workspace while the 3.7 one is
installed too, with the remedy naming it (`cmd/build.rs`,
`an_out_of_tree_4_4_board_resolves_the_4_4_workspace`).
