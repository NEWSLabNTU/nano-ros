---
id: 3034
title: "A per-image NROS_* define that FreeRTOSConfig.h turns into a layout-changing config macro splits StaticTask_t, and the single-carrier gate cannot see it"
status: resolved
type: bug
severity: high
area: [freertos, build, abi]
found: 2026-11-29
resolved: 2026-11-30
resolved_in: "fix/3034-freertos-layout-symbol"
related: [phase-575]
---

## What happens

Issue 1657's rule is that a FreeRTOS `config*` fact reaches the compiler
through `FreeRTOSConfig.h` only, because a build file can only ever reach SOME
of the compilers that include it. `check-freertos-config-single-carrier`
enforces it by refusing `-Dconfig*` on any command line.

A per-image input reaches FreeRTOS differently: as an `NROS_*` define that the
shared header branches on.
- `NROS_FREERTOS_LEVEL_IMAGE` turns `configUSE_TIME_SLICING` off.
- `NROS_FREERTOS_HEAP_KB` sizes `configTOTAL_HEAP_SIZE`.

Its carriers are `nros_freertos_config_define` on the cmake road (the
`freertos_config` INTERFACE target) and the board crate's `build.rs` on the
cargo road. On the cmake road, neither reaches the C that cargo compiles there,
zenoh-pico in `zpico-sys` among it.

That is harmless while the macro the header chooses changes only BEHAVIOUR
(time slicing) or a value only the kernel's own files use (the heap size). It
is issue 1657's split again the moment a branch chooses a macro that changes a
type's LAYOUT. `StaticTask_t`, `StaticQueue_t` and `StaticSemaphore_t` are
allocated by zenoh-pico itself (`xTaskCreateStatic`,
`xSemaphoreCreateRecursiveMutexStatic`), so the kernel and zenoh-pico would
disagree on their size.

## Found

Phase-575 W5's first build did exactly that. It was caught by reading, before
any image was published, and no merged code has it.
- `NROS_FREERTOS_BUDGET_SERVER` (a per-image input, through the carriers
  above) turned on `configGENERATE_RUN_TIME_STATS`.
- That adds `ulDummy16` to `StaticTask_t` (kernel V11.2, FreeRTOS.h line
  3203).
- The kernel was built with it and zenoh-pico without it.
- The gate passed: the command line carried `-DNROS_FREERTOS_BUDGET_SERVER=1`,
  not `-Dconfig*`.

W5 now charges CPU time in the kernel's switch hooks instead. They expand
only in `tasks.c`, so no layout changes.

## Why the gate missed it

Its reach is narrower than its rule (issue 0196's shape). The rule is "a
layout-sensitive kernel fact has one carrier". The gate checks "no `config*`
token on a command line". A header branch that selects a `config*` macro from
a non-`config` define is the same fact with a different carrier, and nothing
checks it.

## Proposal (as filed)

Both, because each catches what the other cannot:
1. **Static, in the gate.** For every `#if` in `FreeRTOSConfig.h`,
   `nros_freertos_family_config.h` and the boards' configs that tests a macro
   no single carrier sets, refuse a branch that defines a layout-sensitive
   `config*` macro. Layout-sensitive means a macro that `FreeRTOS.h` tests
   inside a `Static*_t` definition. That list is DERIVED from the pinned
   `FreeRTOS.h`, never written by hand, so a kernel bump cannot leave it
   stale.
2. **At link time, in the image.** Each side of the split states its view
   of the layout:
   - the kernel's TU defines a symbol named for its sizes, e.g.
     `nros_freertos_layout_task88_queue80`;
   - every cargo-built FreeRTOS C TU references the symbol named for ITS
     sizes, through `nros-board-common`'s FreeRTOS build helper.

   A disagreement becomes an undefined reference that names both sizes at
   link, instead of an overrun at run time. This covers carriers the
   static check cannot read, such as a vendor port's own config.

## Related

- [Issue 1657](1657-freertos-zenoh-cmake-images-open-a-session-and-never-tick.md):
  the same split through `-DconfigUSE_TRACE_FACILITY`, which deadlocked every
  cmake-built zenoh FreeRTOS image.
- [phase-575 W5](../../roadmap/phase-575-r5f-out-of-tree-board.md): where it was
  found, and the layout-free design it moved to.

## Resolution

Both halves landed.

**At link time.** `packages/boards/nros-board-freertos/config/nros_freertos_layout.h`
mints a symbol from the sizes of `StaticTask_t`, `StaticQueue_t`,
`StaticTimer_t`, `StaticEventGroup_t` and `StaticStreamBuffer_t` (the assembler
prints each `sizeof` through an `"i"` operand's `%c`).
- The kernel's TU, `nros_freertos_layout_kernel.c`, defines it. It is compiled
  INTO the kernel on every road: `nros_board_common::freertos_build::kernel_layout_definition`
  in `nros-board-freertos` and `nros-board-freertos-posix` (cargo), and
  `nros_freertos_kernel_layout()` after the platform shim (cmake). A kernel cmake
  only has headers for (S32DS's IDE build) gets it in the platform shim instead,
  compiled against the same `FreeRTOSConfig.h`.
- Every other FreeRTOS TU force-includes the header
  (`freertos_build::require_kernel_layout`): zenoh-pico and its shim in
  `nros-zpico-build`, and the boards' lwIP, platform and glue archives. Each
  references the symbol for ITS sizes from a retained COMDAT section, so an
  agreeing image keeps one pointer-sized record.
- A TU on another layout fails the link. The referencing section's name, which
  ld prints on the same line, says where the kernel's side is:
  `nm <kernel lib> | grep nros_freertos_layout_`. GNU ld cannot print both sizes
  from one undefined reference.

Two measured traps the header avoids: a reference in an ordinary section is
discarded by `--gc-sections`, and one in a non-allocated section links with the
symbol undefined. Either would have passed the bug. A 32-bit word or a
read-only section would refuse the POSIX port's position-independent link, so
the reference is an address-sized word in a writable section.

**Static.** `just check freertos-config-branch-carriers` refuses a config header
that defines a layout-changing `config*` macro under a branch on (or with a
value from) a macro the headers never define. The layout set is derived from
the pinned `FreeRTOS.h` by `scripts/lib/freertos_layout.py`: 21 macros on
V11.2.0, `configGENERATE_RUN_TIME_STATS` among them. Planting phase-575 W5's
budget-server branch in the family config is refused at its line.

**The negative control.** `just check freertos-layout-link` compiles the
kernel's TU and two consumer TUs against the pinned kernel and a real board
config, on the host (GCC_POSIX, PIE) and on arm-none-eabi (ARM_CM3), with
`--gc-sections`. Agreeing TUs link with one shared record. One TU with
`configUSE_TRACE_FACILITY` flipped (a macro taken from the derived set) is
refused with the remedy line. Both kernel-dependent gates run in gate.yml's job
that provisions the kernel and the pinned arm-none-eabi-gcc, on pull requests
and the merge queue.

**Real images.** Built and booted on this branch: the mps2-an385 C (cmake road)
and Rust (cargo road) talker/listener pairs, which hold
`nros_freertos_layout_task104_queue80_timer44_event32_stream40`, and the POSIX
port's C zenoh entry (`task192_queue160_timer88_event64_stream80`).
`test_rtos_pubsub_e2e` for FreeRTOS Rust and C and
`freertos_posix_c_entry_delivers_over_zenoh` pass.
