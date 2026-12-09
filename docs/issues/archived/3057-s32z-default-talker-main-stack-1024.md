---
id: 3057
title: "The default talker does not build for s32z270-rtu0-zephyr: the SoC's 1 KiB main stack outranks the nano-ros floor"
status: migrated
type: bug
severity: medium
area: [boards, zephyr]
related: [2400, phase-593]
found: 2026-11-30
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5788
---

**Remaining (2026-12-07):** fix on main (2107cfdc3d); acceptance needs the s32z270-rtu0-zephyr build with hal_nxp (default Rust and C++ talkers, no os_config), and no host has it.

**Found by** NXP 175 during phase-593's end-of-RAM survey, at main
`1e951acb5f` (Zephyr 3.7, SDK 0.16.8). It was a build only, with no board.

## What happens

`nros new <ws> --board s32z270-rtu0-zephyr --template talker`, then
`nros build`, fails for both languages:

- Rust stops at configure:
  ```text
  nros: CONFIG_MAIN_STACK_SIZE=1024 is below the 32768 bytes a Rust nano-ros image needs on this board ...
  ```
- C++ stops at compile:
  ```text
  #error "nros: CONFIG_MAIN_STACK_SIZE is below the executor's necessary minimum (NROS_EXECUTOR_MAIN_STACK_MIN = 2 x NROS_EXECUTOR_VALUE_SIZE)..."
  ```

The value comes from the SoC defconfig, which sets
`CONFIG_MAIN_STACK_SIZE=1024`. That outranks the default nano-ros gives the
main stack, so both floors fire. Both refusals are correct; the defect is
that the in-tree board's own default image hits them.

Workaround: an image `os_config` fragment raising the stack,
`[image.zephyr] os_config = ["prj-stack.conf"]` with
`CONFIG_MAIN_STACK_SIZE=32768` (Rust) or `16384` (C++).

## Related: Zephyr's libc arena overlaps a section on this board

phase-593's survey found that s32z270-rtu0 runs from SRAM, so the linker's
4-byte `.last_section` marker is allocated at `_end`, inside RAM. Zephyr's
libc, with `CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE=-1` (the default here),
starts its arena at `_end` and so covers that marker. The marker only
records where the image ends for a loader, so overwriting it at run time is
probably harmless. Still, it is an arena overlapping an allocated section,
which is a fact about Zephyr and not about nano-ros. phase-593's arena
starts past it (RFC-0034 D9). The libc arena overlap is upstream-relevant
and is recorded here, not fixed.

## Fix

The board package states the main stack its images need, in its own
`prj.conf` or as a board knob, so it wins over the SoC defconfig. Check the
other in-tree Zephyr boards for a SoC defconfig that sets the main stack below
the floor.

## Acceptance

The default Rust and C++ talkers build for `s32z270-rtu0-zephyr` with no
`os_config` stated.
