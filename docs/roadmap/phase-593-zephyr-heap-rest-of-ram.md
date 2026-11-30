# Phase 593 — An unstated Zephyr heap is the rest of RAM

**Status (2026-11-30). OPEN: RFC-0034 D9 ruled 2026-11-30 (user); W0 in
progress (end-of-RAM survey, 3 of 5 boards), nothing built.** Implements
[RFC-0034 D9](../design/0034-platform-layer-split.md). Closes
[issue 3055](../issues/3055-zephyr-rust-default-heap-overflows-small-ram.md).

## Why

The Zephyr arena behind `nros_platform_alloc` is a fixed `.bss` static, sized
by a Kconfig arm that depends on the image's capabilities and not on the
board. On a board with less RAM than the in-tree ones, the first image
overflows at link: the default Rust talker on the MR-CANHUBK344 (320 KB)
overflowed by 3,928 B against a 116,432 B heap. Each small-RAM board in tree
hand-sets `[knobs.memory] heap_bytes` (rpi-pico-w 32,768, below its own
measured talker floor; s32z270-rtu0), and an out-of-tree board inherits none
of that. D9 makes an unstated heap the RAM the link leaves free and keeps the
derived arm as a link-time floor.

## Scope

- **In:** Zephyr targets with no MMU, no `USERSPACE` and a non-POSIX arch:
  mps2_an385, nucleo_f767zi, rpi_pico/rp2040/w, s32z270dc2_rtu0_r52 and the
  out-of-tree mr_canhubk3. W0 confirms each board's end of RAM is free.
- **Fixed static, unchanged:** `native_sim` (ARCH_POSIX), MMU and
  `USERSPACE` builds, and any image or board that states a heap size.
- **Out:** FreeRTOS, ThreadX and bare metal. The executor backing static is
  not touched. That area waits for the release window, and this phase stops
  and asks before any item reaches it.

## Work items

### W0 — Measure before choosing

- **Owner:** nros 241.
- **Status:** OPEN
- **libc arena peak.** Peak libc `malloc` use (C++ `new`, picolibc's own),
  read with `CONFIG_SYS_HEAP_RUNTIME_STATS` on `z_malloc_heap` after 20 s
  against a live peer. Images: zenoh C, C++ and Rust talker, listener,
  service and action server/client, plus Cyclone C and C++, on native_sim and
  mps2_an385. The fixed libc size W4 chooses is the worst peak plus headroom,
  written down with each number.
- **End-of-RAM survey.** For each in-scope board, from a linked default
  image: every allocated section and symbol placed in the SRAM region above
  `_end` (stacks, `noinit`, no-cache, a second SRAM bank chosen as
  `zephyr,sram`). A board where anything sits above `_end` is out of scope
  until it is understood.
- **Baseline RAM.** Per board, statics and the arm the image gets today, so
  W5's change is a measured delta.
- **Acceptance:** the three tables above, committed in this document.

#### End-of-RAM survey (2026-11-30, host 241, Zephyr 3.7.2)

Default `talker` template, built by `nros build` from `main`. "Free" is
SRAM end minus `_end`. "Above `_end`" lists every allocated section placed
in the SRAM region past `_end`.

| Board | Lang | SRAM | `_end` | Free | Above `_end` | Heap today |
| --- | --- | --- | --- | --- | --- | --- |
| mps2-an385 | Rust | 4096 KiB at 0x20000000 | 0x20070338 | 3,734,728 B | none | derived |
| mps2-an385 | C++ | 4096 KiB at 0x20000000 | 0x200707a8 | 3,733,592 B | none | derived |
| nucleo-f767zi | Rust | 384 KiB at 0x20020000 | 0x2005a080 | 155,520 B | none | derived |
| nucleo-f767zi | C++ | 384 KiB at 0x20020000 | 0x20056200 | 171,520 B | none | derived |
| rpi-pico-w | C++ | 264 KiB at 0x20000000 | 0x2002bf60 | 90,272 B | none | 32,768 (board knob) |

Still to survey:
- rpi-pico-w Rust: not built on 241, which has no `thumbv6m-none-eabi`
  target.
- s32z270-rtu0: 241's west workspace has no `hal_nxp`.
- mr_canhubk3: an out-of-tree board, so NXP 175 surveys it.

On every board surveyed so far, nothing sits above `_end`, and the RAM left
free after the current heap is 90 to 172 KiB on the two small boards. Under
D9 the heap would take that RAM.

### W1 — The arena over `[_end, SRAM end)`

- **Owner:** unassigned.
- **Status:** OPEN
- `zpico-alloc` gains an arena over a region given at init, beside the
  const-generic `FreeListHeap<N>`. `zephyr_heap.rs` uses it when no size is
  stated, and is initialised before the first allocation (D4's init order) at
  the same alignment Zephyr's libc uses for `-1`.
- Kconfig: an unstated `NROS_MEMORY_HEAP_BYTES` means "rest of RAM" on
  in-scope targets. The arm and its derived terms
  (`zephyr/cmake/nros_heap_floor.cmake`) become `NROS_MEMORY_HEAP_FLOOR`.
- **Acceptance:** on mps2_an385 under QEMU, the C and Rust talkers boot,
  publish, and print an arena span equal to SRAM end minus `_end`. Each
  image's `nros: heap peak` is unchanged from the W0 baseline.

### W2 — The floor and the end-of-RAM check refuse at build

- **Owner:** unassigned.
- **Status:** OPEN
- A linker fragment `ASSERT`s that free RAM is at least
  `NROS_MEMORY_HEAP_FLOOR`. Its message names `heap_bytes`, the floor and
  the free bytes.
- A post-link check, on both the `nros build` road and a plain `west build`
  (a POST_BUILD step), refuses an image that places anything in SRAM above
  `_end`. The refusal names the board and the section; it never writes over
  the section.
- **Acceptance:** two negative controls. An image stating a floor above its
  free RAM fails at link with the message. A test image that places a
  `noinit` section at the end of RAM is refused by the post-link check.

### W3 — The floor and the span stay visible

- **Owner:** unassigned.
- **Status:** OPEN
- The image carries the floor as a symbol (`nros_heap_floor_bytes`).
  `just mem-report` and the sizing descriptor report statics, floor and
  arena span (from `_end` and the SRAM end in the ELF), so "how much RAM
  does this image need" is answered by statics plus floor.
- The boot record prints the arena span it got beside the floor.
- **Acceptance:** `mem-report` on a W1 image lists the three numbers, and
  they agree with the boot print.

### W4 — libc gets a fixed arena

- **Owner:** unassigned.
- **Status:** OPEN
- `COMMON_LIBC_MALLOC_ARENA_SIZE` defaults to W0's measured size on the
  in-scope targets, so the two arenas never both claim the rest of RAM.
  Cyclone keeps its own measured 256 KiB (issue 1633).
- **Acceptance:** each W0 image boots and runs its 20 s against a live peer
  with no libc exhaustion. The libc peak reported is below the chosen size
  by at least the stated headroom.

### W5 — Board heap knobs go

- **Owner:** unassigned.
- **Status:** OPEN
- Drop `[knobs.memory] heap_bytes` from rpi-pico-w-zephyr and
  s32z270-rtu0-zephyr, and the hand-set heap notes in nucleo-f767zi-zephyr.
  Each board gets a boot check: its default talker's boot record prints an
  arena at least as large as the floor, and a heap peak below it.
- **Acceptance:** the default Rust talker on the MR-CANHUBK344 links with no
  `heap_bytes` stated (issue 3055's regression case) and boots to its session
  open (run by NXP 175 on the board). Each dropped knob has its boot check in
  a lane.

### W6 — Docs

- **Owner:** unassigned.
- **Status:** OPEN
- The `NROS_MEMORY_HEAP_BYTES` Kconfig help, the Zephyr platform guide and
  the add-a-board page say what an unstated heap is, what the floor refusal
  means and when to state a size.
- **Acceptance:** `just check book-audience` and the knob reference gates
  pass.

## Order

W0 first, because W4's size and the scope list depend on it. W1 and W2 go
together, since the floor is what makes W1 safe to ship. W3 and W4 follow,
then W5 board by board, and W6 last.
