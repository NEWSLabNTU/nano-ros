---
id: 3034
title: "A per-image NROS_* define that FreeRTOSConfig.h turns into a layout-changing config macro splits StaticTask_t, and the single-carrier gate cannot see it"
status: open
type: bug
severity: high
area: [freertos, build, abi]
found: 2026-11-29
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

## Proposal (not built)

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

- [Issue 1657](archived/1657-freertos-zenoh-cmake-images-open-a-session-and-never-tick.md):
  the same split through `-DconfigUSE_TRACE_FACILITY`, which deadlocked every
  cmake-built zenoh FreeRTOS image.
- [phase-575 W5](../roadmap/phase-575-r5f-out-of-tree-board.md): where it was
  found, and the layout-free design it moved to.
