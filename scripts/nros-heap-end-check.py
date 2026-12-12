#!/usr/bin/env python3
"""Refuse a Zephyr image whose rest-of-RAM heap would overwrite a section.

phase-593 W2. On a rest-of-RAM image (`CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM`)
the heap arena runs from the end of the image's highest SRAM placement to the
SRAM end, set up at boot (`nros-platform-zephyr/src/platform.c`). The start is
`_end`, or the end of the load region when the image runs from SRAM and that
ends higher (s32z270: `.last_section` sits AT `_end`, inside RAM). Anything
the link places in SRAM at or above that start -- a `noinit` region pinned to
the top of RAM, a board's DMA buffer -- would be handed out as heap and
overwritten. This check runs after `zephyr_final` links, on both the
`nros build` road and a plain `west build` (a Zephyr post-build command), and
refuses such an image, naming the board and the section. It never moves or
writes over anything.

    nros-heap-end-check.py --elf zephyr.elf --sram-base 0x20000000
                           --sram-size-kib 4096 [--board <name>]
    nros-heap-end-check.py --self-test

Exit 0: no section in the arena. Exit 1: refused (one line per section).
Exit 2: the ELF lacks a symbol the arena start is computed from.
"""

from __future__ import annotations

import argparse
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
import zephyr_heap_arena as arena  # noqa: E402  the one spelling of the arena's span
from zephyr_heap_arena import SHF_ALLOC, Section, arena_start  # noqa: E402

# #5701 -- libc's fixed arena on a rest-of-RAM image (zephyr/Kconfig). At or
# below it, a C++ `operator new` that still allocates from libc runs dry.
LIBC_ARENA_FIXED_MAX = 4096


def cxx_refusal(kconfig: dict[str, str] | None, symbols: dict[str, int]) -> str | None:
    """Why a C++ image's `operator new` would allocate from libc's tiny arena.

    None when the image has no C++, is not on the rest-of-RAM heap, gives libc
    more than the fixed arena, links no `operator new`, or links nano-ros's own
    operators (`zephyr/nros_cxx_heap.cpp`, which leaves its marker)."""
    if not kconfig or kconfig.get("CONFIG_CPP") != "y":
        return None
    if kconfig.get("CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM") != "y":
        return None
    try:
        libc = int(kconfig.get("CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE", ""), 0)
    except ValueError:
        return None
    if libc < 0 or libc > LIBC_ARENA_FIXED_MAX:
        return None
    if not any(n in symbols for n in arena.CXX_NEW_SYMBOLS):
        return None
    if arena.CXX_ON_NROS_HEAP in symbols:
        return None
    return (f"this C++ image links a global `operator new` that allocates from libc, "
            f"whose arena here is {libc} bytes (CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE), "
            f"because the nros heap takes the rest of RAM. Application C++ runs that "
            f"dry at boot and aborts. nano-ros's operators "
            f"(zephyr/nros_cxx_heap.cpp) put C++ allocations on the nros heap; they "
            f"are not linked here")


def refusals(sections: list[Section], symbols: dict[str, int], sram_base: int,
             sram_size: int, addr_bits: int = 64) -> list[str]:
    """Every allocated SRAM section that overlaps the arena, as a message."""
    return [f"`{s.name}` at {s.addr:#x}..{s.addr + s.size:#x} ({s.size} B)"
            for s in arena.overlapping(sections, symbols, sram_base, sram_base + sram_size,
                                       addr_bits)]


def self_test(quiet: bool = False) -> int:
    base, size = 0x20000000, 0x1000
    syms = {"_end": 0x20000800}
    ok = [Section(".bss", 0x20000700, 0x100, SHF_ALLOC),
          Section(".debug_info", 0x0, 0x4000, 0),
          Section("text", 0x0, 0x500, SHF_ALLOC)]
    cases = [
        ("statics below _end pass", ok, syms, 0),
        ("a noinit block at the top of RAM is refused",
         ok + [Section(".noinit_top", 0x20000f00, 0x100, SHF_ALLOC)], syms, 1),
        ("a section straddling _end is refused",
         ok + [Section(".dma", 0x200007f0, 0x20, SHF_ALLOC)], syms, 1),
        ("an empty section at _end passes",
         ok + [Section(".last_section", 0x20000800, 0, SHF_ALLOC)], syms, 0),
        # s32z270: the image runs from SRAM and its load region ends past
        # `_end`, so a 4-byte marker AT `_end` is below the arena, not in it.
        ("a marker at _end below the load end passes",
         ok + [Section(".last_section", 0x20000800, 4, SHF_ALLOC)],
         {**syms, "__rom_region_start": 0x20000000, "_flash_used": 0x810}, 0),
        # #6484 -- fvp_baser_aemv8r: the image runs from SRAM at 0 but
        # `__rom_region_start` is the flash base, so `_flash_used` is the load
        # end minus it, negative, stored wrapped. Summed in `uintptr_t` (64
        # bits here) it is the load end again, 4 bytes past `_end`: the marker
        # is below the arena.
        ("a wrapped load end on a 64-bit image passes",
         ok + [Section(".last_section", 0x20000800, 4, SHF_ALLOC)],
         {**syms, "__rom_region_start": 0x88000000,
          "_flash_used": (0x20000804 - 0x88000000) & (2**64 - 1)}, 0),
        ("the same marker with no SRAM load region is refused",
         ok + [Section(".last_section", 0x20000800, 4, SHF_ALLOC)], syms, 1),
        ("a section past the SRAM end is not this check's",
         ok + [Section(".ext", 0x30000000, 0x100, SHF_ALLOC)], syms, 0),
    ]
    kc = {"CONFIG_CPP": "y", "CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM": "y",
          "CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE": "4096"}
    newsym = {"_Znwj": 0x1000}
    cxx_cases = [
        ("a C++ image with libc's operator new and a 4 KiB arena is refused", kc, newsym, True),
        ("nano-ros's operators linked: passes", kc,
         {**newsym, arena.CXX_ON_NROS_HEAP: 0x2000}, False),
        ("no operator new linked: passes", kc, {}, False),
        ("a larger libc arena (Cyclone's 256 KiB): passes",
         {**kc, "CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE": "262144"}, newsym, False),
        ("no C++: passes", {**kc, "CONFIG_CPP": "n"}, newsym, False),
        ("a stated heap (not rest of RAM): passes",
         {k: v for k, v in kc.items() if k != "CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM"},
         newsym, False),
    ]
    bad = 0
    for name, kconf, sy, want in cxx_cases:
        if (cxx_refusal(kconf, sy) is not None) != want:
            print(f"self-test FAIL: {name}", file=sys.stderr)
            bad += 1
    for name, secs, sy, want in cases:
        got = len(refusals(secs, sy, base, size))
        if got != want:
            print(f"self-test FAIL: {name}: {got} refusal(s), want {want}", file=sys.stderr)
            bad += 1
    if bad:
        return 1
    if not quiet:
        print(f"nros-heap-end-check: self-test {len(cases) + len(cxx_cases)} case(s) OK")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--elf")
    ap.add_argument("--sram-base", type=lambda v: int(v, 0))
    ap.add_argument("--sram-size-kib", type=int)
    ap.add_argument("--board", default="this board")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    # The negative controls run on every check too (they are pure and take
    # well under a millisecond), so a refusal rule that stopped refusing
    # fails the link that relies on it rather than passing it.
    if self_test(quiet=True):
        print("nros: the heap end-of-RAM check failed its own self-test, so its "
              "verdict on this image cannot be trusted", file=sys.stderr)
        return 2
    if not (a.elf and a.sram_base is not None and a.sram_size_kib):
        ap.error("--elf, --sram-base and --sram-size-kib are required")
    facts = arena.read_elf(a.elf)
    sections, symbols = facts.sections, facts.symbols
    if "_end" not in symbols:
        print(f"nros: {a.elf} has no `_end` symbol, so where the heap starts on "
              f"{a.board} cannot be checked", file=sys.stderr)
        return 2
    cxx = cxx_refusal(arena.read_kconfig(a.elf), symbols)
    if cxx:
        print(f"nros: on {a.board}, {cxx}.", file=sys.stderr)
        return 1
    found = refusals(sections, symbols, a.sram_base, a.sram_size_kib * 1024, facts.addr_bits)
    if not found:
        return 0
    sram_end = a.sram_base + a.sram_size_kib * 1024
    start = arena_start(symbols, a.sram_base, sram_end, facts.addr_bits)
    print(f"nros: on {a.board} the heap is the RAM above this image "
          f"({start:#x}..{sram_end:#x}), and the link placed "
          f"{'a section' if len(found) == 1 else 'sections'} there, which the heap "
          f"would overwrite:", file=sys.stderr)
    for line in found:
        print(f"  {line}", file=sys.stderr)
    print("Move the section below `_end`, or state [image.<id>.knobs.memory] "
          "heap_bytes for a fixed arena.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
