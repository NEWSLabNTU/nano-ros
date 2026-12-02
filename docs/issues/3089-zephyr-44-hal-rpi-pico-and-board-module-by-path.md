---
id: 3089
title: "`hal_rpi_pico` is missing from the Zephyr 4.4 store workspace, and an out-of-tree board cannot name a module by path"
status: open
type: bug
severity: medium
area: [setup, boards, zephyr, store]
found: 2026-12-02
---

## What happens

An out-of-tree board project (XIAO RP2350) builds board `xiao-rp2350-zephyr`
(out of tree), which maps to Zephyr's `xiao_rp2350/rp2350a/m33`. It fails at
nano-ros 7b81934ce678 on the Zephyr v4.4.0 line, because the RP2350's HAL
module is not in the store workspace. The board then has no way to name the
module itself.

1. `nros-sdk-index.toml` `[zephyr_module.hal_rpi_pico]` states
   `lines = ["3.7"]`, so the 4.4 store workspace (`~/.nros/workspaces/zephyr/4.4`)
   has no `modules/hal/rpi_pico`. Zephyr 4.4's own `west.yml` pins
   `hal_rpi_pico` (562b41e10a1d). The row says "3.7 only: the board is measured
   on the 3.7 line", which was true for the Pico W row it was added for. It is
   not true of the module: Zephyr 4.4 expects it for every RP2040/RP2350 board.
2. `[board.zephyr] modules` resolves a module only inside the west workspace
   topdir (`board_zephyr_modules`,
   `packages/cli/nros-cli-core/src/cmd/build.rs:7955` on main c6369fa3bf). An
   out-of-tree board cannot name a module that lives outside it, such as one in
   its own project.
3. The direct route is refused too. `[image.zephyr.build] cmake_args =
   ["-DZEPHYR_EXTRA_MODULES=..."]` names an owned define
   (`builder/owned_defines.rs`: "a module the board needs goes in its
   descriptor's `[board.zephyr] modules`"), which leads back to 2.

So the only fix open to the project is to edit the shared store workspace.

## Workaround in the project

Clone `hal_rpi_pico` at 562b41e10a1d into the project, and export the
environment variable `EXTRA_ZEPHYR_MODULES` naming it. Zephyr merges that with
the `-DZEPHYR_EXTRA_MODULES` nros passes. The workaround depends on Zephyr's
environment fallback, which nano-ros neither documents nor gates.

## Fix direction (a suggestion, not a ruling)

- Add `"4.4"` to `[zephyr_module.hal_rpi_pico] lines`. The revision follows
  the zephyr pin through `import:`, as the row already says.
- Let a board descriptor name a module by path outside the west topdir: for
  example, a path relative to the descriptor or the project, resolved through
  the one source ladder (`nros locate`). An out-of-tree board can then bring a
  module the store does not hold, without writing into the shared store.
