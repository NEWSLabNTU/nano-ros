"""Where a rest-of-RAM Zephyr image's heap arena lies, read from the ELF.

phase-593. On an image built with `CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM` the
nano-ros heap arena is the SRAM the link left free, set up at boot by
`nros-platform-zephyr/src/platform.c`. Its start is `_end`, or the end of the
load region when the image runs from SRAM and that ends higher (s32z270's
`.last_section` sits AT `_end`, inside RAM). This module is the one Python
spelling of that rule: the post-link refusal (`scripts/nros-heap-end-check.py`)
and `just mem-report` both read it here.

Nothing here runs a tool or needs a package: the post-link check runs on the
user's own Python, so the ELF is read with the standard library alone.
"""

from __future__ import annotations

import os
import re
import struct
from dataclasses import dataclass

SHF_ALLOC = 0x2
# The boot code rounds the start up and the length down to this.
REGION_ALIGN = 16
START_SYMBOLS = ("_end", "__rom_region_start", "_flash_used")
FLOOR_SYMBOL = "nros_heap_floor_bytes"


@dataclass(frozen=True)
class Section:
    name: str
    addr: int
    size: int
    flags: int


def arena_start(symbols: dict[str, int], sram_base: int, sram_end: int,
                addr_bits: int = 64) -> int:
    """The arena's first byte before alignment, as the boot code computes it.

    The boot code adds `__rom_region_start + _flash_used` in `uintptr_t`, so
    the sum WRAPS at the address width (`addr_bits`, the ELF's class). It
    matters: on fvp_baser_aemv8r the image runs from SRAM at 0 while
    `__rom_region_start` is the flash base 0x88000000, so the linker's
    `_flash_used` (the load end minus that base) is negative and stored as
    0xffffffff785ed804, and only the wrapped sum is the real load end
    (#6484)."""
    end = symbols["_end"]
    load_end = (symbols.get("__rom_region_start", 0) + symbols.get("_flash_used", 0)) & (
        (1 << addr_bits) - 1)
    if sram_base < load_end <= sram_end and load_end > end:
        return load_end
    return end


def arena_span(symbols: dict[str, int], sram_base: int, sram_end: int,
               addr_bits: int = 64) -> tuple[int, int]:
    """`(base, length)` the boot code hands the arena: aligned as it aligns."""
    start = arena_start(symbols, sram_base, sram_end, addr_bits)
    base = -(-start // REGION_ALIGN) * REGION_ALIGN
    if base >= sram_end:
        return base, 0
    return base, (sram_end - base) // REGION_ALIGN * REGION_ALIGN


def overlapping(sections: list[Section], symbols: dict[str, int], sram_base: int,
                sram_end: int, addr_bits: int = 64) -> list[Section]:
    """Every allocated SRAM section the arena would hand out."""
    start = arena_start(symbols, sram_base, sram_end, addr_bits)
    return [s for s in sections
            if s.flags & SHF_ALLOC and s.size
            and s.addr + s.size > start and s.addr < sram_end]


@dataclass(frozen=True)
class ElfFacts:
    sections: list[Section]
    symbols: dict[str, int]
    floor: int | None  # the image's stated floor, or None when it carries none
    addr_bits: int = 64  # the ELF's class: the width `uintptr_t` sums wrap at


def read_elf(path: str) -> ElfFacts:
    """Sections, the arena-start symbols and the floor symbol's VALUE.

    A minimal ELF32/ELF64 reader (section headers, `.symtab`, one symbol's
    bytes); raises ValueError on a file that is not an ELF."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] != b"\x7fELF":
        raise ValueError(f"{path} is not an ELF file")
    is64 = data[4] == 2
    end = "<" if data[5] == 1 else ">"
    if is64:
        shoff, = struct.unpack_from(end + "Q", data, 0x28)
        shentsize, shnum, shstrndx = struct.unpack_from(end + "HHH", data, 0x3A)
        sh_fmt, sym_fmt = end + "IIQQQQIIQQ", end + "IBBHQQ"
    else:
        shoff, = struct.unpack_from(end + "I", data, 0x20)
        shentsize, shnum, shstrndx = struct.unpack_from(end + "HHH", data, 0x2E)
        sh_fmt, sym_fmt = end + "IIIIIIIIII", end + "IIIBBH"
    raw = [struct.unpack_from(sh_fmt, data, shoff + i * shentsize) for i in range(shnum)]
    # (name, type, flags, addr, offset, size, link, info, align, entsize)
    shstr = raw[shstrndx][4]

    def cstr(off: int) -> str:
        return data[off:data.index(b"\0", off)].decode("utf8", "replace")

    sections = [Section(cstr(shstr + h[0]), h[3], h[5], h[2]) for h in raw]
    symbols: dict[str, int] = {}
    floor = None
    for h in raw:
        if h[1] != 2:  # SHT_SYMTAB
            continue
        strtab = raw[h[6]][4]
        for k in range(h[5] // h[9]):
            e = struct.unpack_from(sym_fmt, data, h[4] + k * h[9])
            if is64:
                name, _info, _other, shndx, value, size = e
            else:
                name, value, size, _info, _other, shndx = e
            n = cstr(strtab + name)
            if n in START_SYMBOLS or n in CXX_SYMBOLS:
                symbols[n] = value
            elif n == FLOOR_SYMBOL and size and 0 < shndx < len(raw):
                sec = raw[shndx]
                off = sec[4] + value - sec[3]
                floor = int.from_bytes(data[off:off + size],
                                       "little" if end == "<" else "big")
    return ElfFacts(sections, symbols, floor, 64 if is64 else 32)


# #5701 -- the global `operator new` (ILP32 and LP64 manglings) and the marker
# `zephyr/nros_cxx_heap.cpp` links with nano-ros's own operators.
CXX_NEW_SYMBOLS = ("_Znwj", "_Znwm")
CXX_ON_NROS_HEAP = "nros_cxx_operators_on_nros_heap"
CXX_SYMBOLS = frozenset(CXX_NEW_SYMBOLS + (CXX_ON_NROS_HEAP,))


_KCONFIG = re.compile(r"^(CONFIG_[A-Z0-9_]+)=(.*)$", re.M)


def read_kconfig(elf: str) -> dict[str, str] | None:
    """The `.config` Zephyr writes beside `zephyr.elf`, or None."""
    path = os.path.join(os.path.dirname(os.path.abspath(elf)), ".config")
    try:
        with open(path, encoding="utf8") as fh:
            return {k: v.strip('"') for k, v in _KCONFIG.findall(fh.read())}
    except OSError:
        return None


def sram_range(kconfig: dict[str, str]) -> tuple[int, int] | None:
    """`(base, end)` of `zephyr,sram`, from the image's Kconfig."""
    try:
        base = int(kconfig["CONFIG_SRAM_BASE_ADDRESS"], 0)
        size = int(kconfig["CONFIG_SRAM_SIZE"], 0) * 1024
    except (KeyError, ValueError):
        return None
    return base, base + size
