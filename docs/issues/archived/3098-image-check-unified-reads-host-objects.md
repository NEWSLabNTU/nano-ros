---
id: 3098
title: "`nros image check --no-alloc --tier unified` over a CMake image reads every object in the build dir, host-built ones included"
status: resolved
resolved: 2026-12-04
resolved_in: "with no `--objects` or `--package`, `--tier unified` reads the objects and archives the image's link command names (`link_inputs.rs`: `build.ninja`'s link edge, or a Makefile build's `link.txt`; west reads `zephyr/zephyr.elf`'s edge)"
type: bug
area: [cli]
severity: low
found: 2026-12-03
related: [2667, phase-569]
---

## What happens

With no `--objects` and no `--package`, `--tier unified` reads the image's
whole CMake build dir (`built_image` in `cmd/image_verb.rs`). Measured on the
own-library page's Eigen talker (`mps2-an385-freertos`, zenoh, fixed-size
Eigen types, nothing in the node allocating): `351 of 370 object file(s) read`,
`FAIL: 126 allocator reference(s) bypass nros_platform_alloc`. They fall in
four groups:

1. **Objects that are not in the image at all.** Corrosion's
   `corrosion/required_libs/target/x86_64-unknown-linux-gnu/debug/` archives
   are built for the HOST triple (Corrosion's probe for the native libraries
   a Rust target needs). Their `std` objects carry `malloc`, `posix_memalign`
   and the Rust allocator shims, none of which reach the `thumbv7m` image.
2. **The same object counted several times.** `tcp_lwip.o` is reported from
   `libzenohpico.a`, from two `libnros_cpp-*.a` deps archives and from
   `libnros_cpp.a`; `Talker.cpp.obj` from the object dir and from the package
   archive.
3. **Rust allocator shims** (`__rust_alloc`, `__rust_dealloc`, …) in every
   Rust crate's objects. In this image they resolve to the global allocator
   `nros-platform` defines, so they are the funnel's front, not a bypass.
4. **The FreeRTOS kernel and lwIP's port** (`pvPortMalloc`/`vPortFree` in
   `tasks.c`, `queue.c`, `sys_arch.c`) and zenoh-pico's `tcp_lwip.o`
   (`calloc`/`free`). Whether these are findings for this board is a
   question for the tier's definition, not a reading error.

Groups 1 and 2 are wrong by construction: the tier asks what the IMAGE
calls, and a host-arch object or a second copy of one is not the image.
Group 3 is likely wrong for any image that links `nros-platform`'s
allocator. So on this board the default reports 126 lines and the real
answer (the node allocates nothing) is not visible in them.

`--package <name>` (issue 2667) sidesteps this for a user's own package by
reading only `pkg/<name>`, and is what the book step uses.

## Direction

Read the objects the LINK used, not the directory: the link command
(`build.ninja`'s link edge for the image target, or CMake's file API
codemodel `link.commandFragments`) names the archives and objects that
reached the image, and dedupes by construction. Then decide group 3 (the
shims resolve to the platform's `#[global_allocator]`) and group 4 per
board, in the tier's definition.

Acceptance: the default `--tier unified` on the Eigen talker reads no
host-triple object, reports each object once, and its findings are only
ones the tier's definition calls bypasses.

## Resolved

The default now reads the link command, not the directory. Measured on the
same Eigen talker: `21 of 21 object file(s) read`, `FAIL: 14` (was 351 of 370
and 126).

- Group 1 is gone: the host-triple Corrosion archives are not on the link
  line.
- Group 2 is gone: each object is read once, from the archive the link names.
- Group 3 is gone: no Rust allocator shim is reported, because the objects
  the image links reach it only through `nros-platform`'s allocator.
- Group 4 remains, and is the whole of the 14: the FreeRTOS kernel
  (`event_groups`, `queue`, `stream_buffer`, `tasks`, `timers`) and lwIP's
  `sys_arch` call `pvPortMalloc`/`vPortFree`, and `libnros_cpp.a`'s
  `tcp_lwip.o` calls `calloc`/`free`. Under the tier's current definition
  these are bypasses, and the report says so; whether a board's kernel heap
  counts as the platform backend is a question for the tier, not a reading
  error.

Libraries the link names with `-l` that resolve to no file in the build
(the toolchain's own `libc`, `libgcc`) are listed as not read, never
silently dropped. A build with no link command for the image is refused with
a hint to build it first or name `--objects`.
