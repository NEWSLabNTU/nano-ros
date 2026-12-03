# Phase 593 — An unstated Zephyr heap is the rest of RAM

**Status (2026-12-04). DONE: RFC-0034 D9 ruled 2026-11-30 (user); every work item done.
W5's last two boards merged in PRs #5342 and #5344 (the RPi Pico W's stated 64 KiB, its bench
measurement GitHub #5343), W6 in PR #5359, and W4's boot runs are recorded below.** Implements
[RFC-0034 D9](../../design/0034-platform-layer-split.md). Closes
[issue 3055](../../issues/3055-zephyr-rust-default-heap-overflows-small-ram.md).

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
- **Status:** DONE (2026-12-03). The three tables are below: the end-of-RAM
  survey (which also records each board's statics and the heap it had, the
  baseline), the libc peaks, and W4's arena-against-floor table derived from
  them. native_sim's libc peak was not measured; it keeps its fixed heap
  under D9, so nothing here depends on it.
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
  until it is understood (W0 found one, s32z270's `.last_section`; see below).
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
| mr_canhubk3 | Rust | 320 KiB at 0x20400000 | 0x2044cf58 | 12,456 B | none | 98,304 (stated; the default overflows) |
| mr_canhubk3 | C++ | 320 KiB at 0x20400000 | 0x2044d340 | 11,456 B | none | derived 114,688 |
| s32z270-rtu0 | Rust | 7168 KiB at 0x32100000 | 0x3245fdc0 | 3,801,664 B | `.last_section`, 4 B at `_end` | 2,097,152 (board knob) |
| s32z270-rtu0 | C++ | 7168 KiB at 0x32100000 | 0x3245b880 | 3,819,392 B | `.last_section`, 4 B at `_end` | 2,097,152 (board knob) |

NXP 175 built the mr_canhubk3 and s32z270-rtu0 rows at main `1e951acb5f`
(SDK 0.16.8). Those builds needed three workarounds that predate PR #5130:
`hal_nxp` through `cmake_args`, `NROS_BOARD_FRAMEWORK=zephyr` for the
out-of-tree Rust entry, and a raised main stack on s32z
([issue 3057](../../issues/3057-s32z-default-talker-main-stack-1024.md)).

What the rows decide:

- **The arena starts above the last allocated SRAM section, not at `_end`.**
  s32z270 runs from SRAM, so the linker's 4-byte `.last_section` marker is
  allocated AT `_end`, inside RAM. An arena starting at `_end` overwrites
  it, and Zephyr libc's own `-1` arena does so on that board today. W1 takes
  the end of the highest allocated section in the SRAM region, aligned, and
  W2's check covers a section at `_end` as well as one beyond it.
- **On mr_canhubk3 the heap is most of the RAM.** Statics leave 12 KiB on
  top of the heap the image has now, and the noinit section ends exactly at
  `_end`. The ITCM (64 KiB) and DTCM (128 KiB) regions are in the linker's
  MEMORY and 0 % used, so 192 KiB sits idle. Using them is out of scope
  here; the arena is the `zephyr,sram` region only.
- **Other arenas.** `CONFIG_HEAP_MEM_POOL_SIZE` is 8,192 on mr_canhubk3 and
  131,072 on s32z270. Both are statics, so the arena follows them.
- **The linked arena is the configured size plus 1,744 B**, the rlsf control
  block. W3 reports both.

Not surveyed: rpi-pico-w Rust, because no Rust image builds for that board
(issue 2962).
The first attempt failed on a missing `thumbv6m-none-eabi`, but the host was
not missing it. The survey workspace sat outside the checkout, unpinned, so
cargo used the user's default `stable` toolchain, which lacks the target; the
pinned toolchain has it, and the refusal was right for `stable`.

#### libc arena peaks (2026-11-30, host 241, mps2-an385 under QEMU)

**Method**, so W3's boot print can be checked against it:
- Each image is built with an extra `os_config` fragment setting
  `CONFIG_SYS_HEAP_RUNTIME_STATS=y` and `CONFIG_QEMU_EXTRA_FLAGS="-s"`.
  Passing `-s` after `nros run --` does not reach QEMU on the west road, and
  neither does a `QEMU_EXTRA_FLAGS` environment variable at build time; the
  Kconfig symbol does.
- The image is run with `nros run` against an auto-started zenoh router.
- Once it is up, `arm-zephyr-eabi-gdb -nx` attaches to `:1234` and reads
  `((struct z_heap *)z_malloc_heap.heap)->max_allocated_bytes`.
- The image is read 15 s after its expect line, or, when nothing is
  expected (no peer), 40 s after boot.

There is no peer, only the router, so the listener, server and client rows
never exchange data: they are a lower bound. The nano-ros heap peak is the
image's own `nros: heap peak` line, at default heap sizes.

| Image (default template) | RMW | libc peak | nano-ros heap peak |
| --- | --- | --- | --- |
| talker, C | zenoh | 88 B | 33,424 B |
| talker, C++ | zenoh | 88 B | 33,424 B |
| talker, Rust | zenoh | 88 B | 35,488 B |
| listener, C | zenoh | 88 B | 32,712 B |
| listener, C++ | zenoh | 88 B | 32,696 B |
| service server, C++ | zenoh | 88 B | 33,064 B |
| service client, C++ | zenoh | 88 B | 34,120 B |
| action server, C++ | zenoh | 88 B | 46,584 B |
| action client, C++ | zenoh | 88 B | 41,424 B |
| talker, C | Cyclone | 41,393 B | not printed |
| talker, C++ | Cyclone | 41,653 B | not printed |

What the numbers decide for W4:
- **On zenoh, libc holds 88 B in every image,** in C, C++ and Rust alike.
  Every nano-ros allocation, the C++ ones included, goes through the
  platform funnel. A fixed libc arena of 16 KiB, the size Zephyr itself
  gives `ARCH_POSIX` and MMU targets, is about 180 times what was measured.
  What it does not cover is the user's own code: a C++ node that allocates
  through `new` or the standard containers allocates from libc, not from the
  nano-ros heap. W4 states that in the Kconfig help, and W3's boot print
  reports the libc peak beside the nano-ros heap.
- **Cyclone uses libc for real.** Its talkers reached about 41 KB within 40 s
  of boot, before they published; the two Cyclone images printed no console
  lines in that time under QEMU. Cyclone keeps its own measured 256 KiB
  (issue 1633), so W4 does not touch it. These rows confirm that number is
  not oversized.
- **native_sim was not measured.** It keeps its fixed heap under D9, and
  Zephyr already gives libc a fixed 16 KiB there (`ARCH_POSIX`).

### W1 — The arena over the free top of SRAM

- **Owner:** unassigned.
- **Status:** DONE (2026-12-01). On mps2_an385 under QEMU the C talker prints
  `nros: heap arena 3829136 bytes at 0x20059270 (the rest of RAM; floor 114688)`
  and the Rust talker 3,833,024 B at 0x20058340; both publish. Heap peaks: C
  33,424 B, equal to W0; Rust 35,776 B, 288 B above W0's 35,488 B, cause not
  traced (W0 was measured on an older main). The libc fixed arena this needs
  landed here too, first at 16 KiB and then at 4 KiB (W4); W4 keeps its boot
  runs.
- The arena spans from the end of the highest allocated section in the
  `zephyr,sram` region (W0: on s32z270 that is past `_end`) to the SRAM end.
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
- **Status:** DONE (2026-12-01). Both negative controls measured on mps2_an385: a floor
  forced to 8,388,608 B fails the link with `nros: the RAM this image leaves
  free is below its heap floor of 8388608 bytes...`; and adding a 256 B
  allocated section at 0x203fff00 to a linked image is refused by
  `scripts/nros-heap-end-check.py`, naming the section. The check runs as a
  Zephyr post-build command, so on both roads; `just check
  zephyr-heap-end-of-ram` runs its seven synthetic cases (including s32z270's
  `.last_section`). ld cannot format numbers, so the link message names the
  floor and `heap_bytes` but not the free bytes; `mem-report` gives those.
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

- **Owner:** nros 241.
- **Status:** DONE (2026-12-02; the descriptor half in this branch, the rest with W1). The floor symbol and the boot print landed with W1.
  `just mem-report` on the mps2_an385 C talker prints statics 365,160 B,
  floor 114,688 B and arena 3,829,136 B at 0x20059270..0x20400000, the same
  arena and floor the boot prints. The arena rule is one Python module
  (`scripts/lib/zephyr_heap_arena.py`) that the W2 check reads too.
- The image carries the floor as a symbol (`nros_heap_floor_bytes`).
  `just mem-report` reports statics, floor and arena span (from `_end` and
  the SRAM end in the ELF), so "how much RAM does this image need" is
  answered by statics plus floor.
- The boot record prints the arena span it got beside the floor.
- **Amended 2026-12-02: the sizing descriptor REFUSES the heap instead of
  stating these numbers.** The item first asked the descriptor to report
  statics, floor and span too. It cannot. The descriptor is written by
  `nros sync` / `nros build` before configure. Statics and span are link
  facts, and the floor is a configure fact resolved from Kconfig
  (`zephyr/cmake/nros_cargo_build.cmake`, the `NROS_MEMORY_HEAP_BYTES`
  ladder) that the descriptor's producer never sees. Stating the floor there
  would be a second derivation of a configure fact (the issue 0460/1025
  class). Having configure write it back is circular, since the descriptor
  is a configure input (Cyclone's heap budget is read from it). So when a
  board states no `[knobs.memory] heap_bytes`, `[target] heap_budget_bytes`
  is refused with a reason that names the facts and the command: the heap is
  the RAM the link leaves free, its floor is fixed at configure, its size at
  link, and `just mem-report <elf>` reports them. The pre-build RAM floor
  (`stated_ram_floor`) names the heap as not counted, with that reason, and
  never prints a bare sum without it.
- **Acceptance:** `mem-report` on a W1 image lists the three numbers, and
  they agree with the boot print (met, above). The descriptor half:
  `an_unstated_zephyr_heap_is_refused_and_named_in_the_ram_floor`
  (nros-cli-core) and `an_unstated_heap_is_named_not_dropped`
  (nros-sizing-descriptor).

### W4 — libc gets a fixed arena

- **Owner:** nros 241.
- **Status:** DONE (2026-12-04). The size is chosen (2026-12-02): 4 KiB, about 46 times W0's
  88 B zenoh peak. Zephyr's 16 KiB measures nothing here, and on mr_canhubk3
  the 12 KiB difference decides whether the C++ talker's arena reaches its
  floor (table below). The boot runs are below: every W0 image boots, none
  exhausts libc, and the worst zenoh libc peak is 92 B, 44 times under 4 KiB.
- **Arena against floor, per W0 survey row** (2026-12-02, arithmetic from the
  survey: free RAM, plus the fixed heap the image no longer carries, minus
  the 4 KiB libc arena and up to 16 B of alignment; the floor check allows
  32 B of slack):

  | Board | Lang | Heap today | Arena under D9 | Floor | Result |
  | --- | --- | --- | --- | --- | --- |
  | mps2-an385 | Rust | derived 114,688 | about 3,845,300 | 114,688 | fits |
  | mps2-an385 | C++ | derived 114,688 | about 3,844,170 | 114,688 | fits |
  | nucleo-f767zi | Rust | derived 114,688 | about 266,100 | 114,688 | fits |
  | nucleo-f767zi | C++ | derived 114,688 | about 282,100 | 114,688 | fits |
  | rpi-pico-w | C++ | 32,768 (board knob) | fixed, unchanged | none | unchanged until W5 |
  | mr_canhubk3 | Rust | 98,304 (stated) | about 106,650 | 114,688 | refused, about 8 KB short |
  | mr_canhubk3 | C++ | derived 114,688 | about 122,030 | 114,688 | fits, about 7.3 KB over |
  | s32z270-rtu0 | Rust | 2,097,152 (board knob) | fixed, unchanged | none | unchanged until W5 |
  | s32z270-rtu0 | C++ | 2,097,152 (board knob) | fixed, unchanged | none | unchanged until W5 |

  The mr_canhubk3 Rust row was already the 3055 failure. The user ruled on
  2026-12-02 to keep the derived floor, so that board states `heap_bytes`
  for Rust and issue 3055 stays open as a documented limitation. At 16 KiB
  the mr_canhubk3 C++ row would have been refused too (about 109,750 B),
  which would have been a regression.
- **Kernel heap.** mr_canhubk3's `HEAP_MEM_POOL_SIZE` of 8,192 is the
  module's own default (`configdefault HEAP_MEM_POOL_SIZE` in
  `zephyr/Kconfig`): Zephyr drivers allocate from it, and
  it was measured on mps2_an385, nucleo_f767zi and native_sim only. Removing
  it on mr_canhubk3 needs that board's link map and a driver survey, so it is
  not done here.
- `COMMON_LIBC_MALLOC_ARENA_SIZE` defaults to W0's measured size on the
  in-scope targets, so the two arenas never both claim the rest of RAM.
  Cyclone keeps its own measured 256 KiB (issue 1633).
- **Acceptance:** each W0 image boots and runs its 20 s against a live peer
  with no libc exhaustion. The libc peak reported is below the chosen size
  by at least the stated headroom.

#### Boot runs (2026-12-04, host 241, mps2-an385 under QEMU, main 727d87bc97)

W0's method and images, unchanged: each default template is built with an
`os_config` fragment setting `CONFIG_SYS_HEAP_RUNTIME_STATS=y` and
`CONFIG_QEMU_EXTRA_FLAGS="-s"`, run with `nros run` against an auto-started
zenoh router, and read with gdb from `z_malloc_heap`'s `max_allocated_bytes`
15 s after its expect line (talkers) or 40 s after boot. "Exhaustion" is a
case-insensitive search of the console for `exhaust`, `malloc failed` and
`ENOMEM`. As in W0 the peer is the router only, so the listener, server and
client rows exchange no data and are a lower bound.

| Image (default template) | RMW | Published | libc peak (of 4 KiB) | Exhaustion | nano-ros arena | nano-ros heap peak |
| --- | --- | --- | --- | --- | --- | --- |
| talker, C | zenoh | 26 lines | 92 B | none | 3,841,616 B | 31,528 B |
| talker, C++ | zenoh | 25 lines | 92 B | none | 3,844,304 B | 31,544 B |
| talker, Rust | zenoh | 25 lines | 92 B | none | 3,845,440 B | 33,592 B |
| listener, C | zenoh | n/a | 92 B | none | 3,839,376 B | 30,488 B |
| listener, C++ | zenoh | n/a | 92 B | none | 3,845,200 B | 30,504 B |
| service server, C++ | zenoh | n/a | 92 B | none | 3,842,192 B | 30,856 B |
| service client, C++ | zenoh | n/a | 92 B | none | 3,842,704 B | 31,984 B |
| action server, C++ | zenoh | n/a | 92 B | none | 3,817,936 B | 44,464 B |
| action client, C++ | zenoh | n/a | 92 B | none | 3,667,920 B | 39,288 B |
| talker, C | Cyclone | none in the window | 41,393 B (of 256 KiB) | none | not printed | not printed |
| talker, C++ | Cyclone | none in the window | 41,653 B (of 256 KiB) | none | not printed | not printed |

What the rows show:
- **The 4 KiB arena holds.** Every zenoh image peaks at 92 B of libc, 4 B
  above W0's 88 B and about 44 times under 4 KiB. The headroom is for user
  code that allocates through `new` or the standard containers, which the
  Kconfig help states.
- **The nano-ros heap is the rest of RAM in every zenoh image** (about
  3.67 to 3.85 MB on mps2-an385), and each peak is at or below its W0
  number at the old fixed sizes.
- **Cyclone is untouched**, as W4 intends: both talkers reproduce W0's libc
  peaks exactly, inside Cyclone's own 256 KiB, and as in W0 print no console
  lines within the window under QEMU.

### W5 — Board heap knobs go

- **Owner:** nros 241.
- **Status:** DONE (2026-12-03), against the amended acceptance below.
  Nucleo-F767ZI and S32Z270 RTU0 landed in PR #5342; the RPi Pico W states
  65,536 by ruling (PR #5344), with its bench run in GitHub #5343.
- Drop `[knobs.memory] heap_bytes` from rpi-pico-w-zephyr and
  s32z270-rtu0-zephyr, and the hand-set heap notes in nucleo-f767zi-zephyr.
  Each board gets a boot check: its default talker's boot record prints an
  arena at least as large as the floor, and a heap peak below it.
- **Acceptance:** the default Rust talker on the MR-CANHUBK344 links with no
  `heap_bytes` stated (issue 3055's regression case) and boots to its session
  open (run by NXP 175 on the board). Each dropped knob has its boot check in
  a lane.

> **Acceptance amended 2026-12-03 (user ruling).** The MR-CANHUBK344 leaves
> W5's acceptance. On a link-only check on Zephyr 4.4 (below), neither a stated
> nor an unstated heap links the default Rust talker there, and the C++ talker
> does not fit with an unstated heap either; the board stays a documented
> limitation under issue 3055, which holds the measurements. No graph-cache or
> DTCM work is planned. The acceptance is: each board W5 drops a stated heap
> from links its default talker with the rest of RAM, and has its boot check
> in a lane or a recorded bench run.

- Measured on 2026-12-03 (Zephyr 3.7, the default C talker, zenoh over
  serial):
  - **Nucleo-F767ZI** stated no heap already, so it was on the rest of RAM.
    Booted in Renode: 155,832 bytes of statics, an arena of 271,616 bytes
    against a floor of 114,688, and a heap peak of 27,992. Its board notes no
    longer describe a hand-set heap. Its Renode cell
    (`zephyr_nucleo_renode_c_zenoh_serial_pubsub_e2e`) now checks the arena
    against the floor and the peak against the arena, through
    `nros_tests::output::assert_rest_of_ram_heap`.
  - **S32Z270 RTU0** drops its stated 2 MiB. The free span of the 7 MiB SRAM
    region is clamped to the allocator's 4 MiB pool limit on a 32-bit target,
    so the arena is 4 MiB. Its link is the `west_s32z270_rtu0_zephyr`
    compile-check row (this host has no `hal_nxp`); its boot runs on the
    board.
  - **RPi Pico W** cannot build its default talker either way. With the stated
    32 KiB, configure refuses it: the image's parameter services alone
    allocate 49,152 bytes. With the knob dropped, the link refuses it: the RAM
    left free is about 2 KiB below the 114,688-byte floor. A stated 65,536
    links (221,429 bytes of RAM of 264 KiB). No lane builds this board and no
    bench boots it, so the choice between a larger stated heap and a smaller
    kernel heap (`CONFIG_HEAP_MEM_POOL_SIZE`, 16 KiB, unmeasured) is open.
    Ruled 2026-12-03: the board states 65,536 (PR #5344), and the bench
    measurement is GitHub #5343.
- **MR-CANHUBK344, link-only builds on 2026-12-03 on a board host** (Zephyr
  4.4, `mr_canhubk3/s32k344`, 320 KiB RAM, out-of-tree board descriptor;
  nothing was flashed).
  - **A plain board conf, Rust talker, no `heap_bytes`:** refused by the
    floor check, as the ruling predicts. The statics take 228,168 bytes, so
    99,512 are free against a floor of 114,688, about 15.2 KB short. That conf
    also has no entropy source (`z_impl_sys_rand_get` undefined), which is
    unrelated to the heap.
  - **The board's tuned demonstration conf, Rust talker, `heap_bytes` =
    98,304:** refused at configure by the main-stack floor (that conf sets
    `MAIN_STACK_SIZE` 16,384 against the 32,768 needed). With 32,768, RAM
    overflows by 36,176 bytes, and the build warns that 98,304 is below the
    derived 114,688.
  - **The tuned conf, C++ talker, no `heap_bytes`:** refused by the floor.
    The statics take 248,888 bytes, so 78,792 are free, 35,928 short. The W0
    survey had this image fitting with about 7.3 KB to spare; that was a plain
    conf and Zephyr 3.7.
  - The largest RAM users in the tuned conf are zenoh's session table
    (83,440 bytes, of which the graph cache is 65,536), the conf's CTF
    tracing buffer (53,248), the shim's stacks (20,480), the main stack, then
    the rclcpp storage (17,384) and the executor (14,688). Without tracing,
    both shortfalls would close; that is not measured.
  - The 128 KiB DTCM and the ITCM hold nothing. Placing statics there would
    also close the gap, but it changes how the image links; the user ruled
    it out for now.
  - `-DNROS_STACK_FLOOR=OFF` did not skip the main-stack floor: GitHub issue
    #5348.

### W6 — Docs

- **Owner:** nros 241.
- **Status:** DONE (2026-12-03, PR #5359). The heap section is "Size the heap on
  Zephyr" in the book's *Configure an image* page; the Zephyr platform page
  and *Add a board* point to it, and the Kconfig help carries the same
  paragraph.
- The `NROS_MEMORY_HEAP_BYTES` Kconfig help, the Zephyr platform guide and
  the add-a-board page say what an unstated heap is, what the floor refusal
  means and when to state a size.
- **Acceptance:** `just check book-audience` and the knob reference gates
  pass.

## Order

W0 first, because W4's size and the scope list depend on it. W1 and W2 go
together, since the floor is what makes W1 safe to ship. W3 and W4 follow,
then W5 board by board, and W6 last.
