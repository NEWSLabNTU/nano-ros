#!/usr/bin/env python3
"""phase-359 W9 — every matrix platform resolves to exactly ONE std flavour.

## Why this exists

`std` and `no_std` are not two spellings of one target set here, and the split
does not follow "host vs embedded" in either direction:

  * `ThreadxLinux` is a `no_std` board running as an ordinary Linux process.
  * `NuttX` is `std` — on an RTOS — via `nros-board-nuttx`, which compiles the
    standard library from source with `build-std`.

So a lane cannot infer flavour from the platform's name or its host-ness, and a
test group that spans both flavours is testing two different products in one
run. That is what phase-359 W9 separates.

## Why DERIVED, not listed

A hand-kept flavour table is the failure mode this repo has already paid for
twice: `lane-filter.sh`'s own header records that a hand-written exclusion list
"rots the moment a platform is added, and the lane then silently skips it"
(issue 0341), and issue 0577 was seven tests that no lane ran at all.

So nothing here is asserted. The flavour of a platform is READ from the board
crates that serve it: a board is `std` iff its own crate root is NOT
unconditionally `#![no_std]` (it links the standard library itself), or its
manifest enables the `"std"` feature on its `nros-platform` dependency. Either
is exactly what makes the standard library reachable in the image it links.

phase-359 W10 stage B — this read `"std"` on the board's `nros` dependency
alone until `nros` lost its `std` feature. `nros-board-linux` is still a `std`
crate (no `#![no_std]`; threads, files, the hosted entry), so the fact moved to
where it is true: the board's own root. The registry
(`packages/boards/board-support.toml`) supplies the board -> platform relation
it already maintains for `check-board-tiers`.

## What is enforced

1. **No platform is served by boards of BOTH flavours.** That is the "one group,
   one flavour" rule: if it ever became true, a lane keyed on the platform would
   silently mix std and no_std images.
2. **Every board row that names a `matrix_platform` resolves.** A row pointing at
   a crate whose manifest cannot be read is a gap, not a pass.

`--print` emits the derived table for `lane-filter.sh` to consume, so the lane
split and this gate cannot disagree — there is one derivation, used twice.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REGISTRY = ROOT / "packages/boards/board-support.toml"
BOARDS_DIR = ROOT / "packages/boards"

# A dependency line enabling the `std` feature. The board's own `[features]`
# table is deliberately NOT consulted: several boards declare a `std` feature
# they never enable, and what decides the image is which features the board
# turns on in its DEPENDENCIES.
STD_DEP_RE = re.compile(r'^\s*(nros|nros-platform|nros-log|nros-core)\s*=.*features\s*=\s*\[[^\]]*"std"')
# Boards depend on other boards — `nros-board-nuttx-qemu` on `nros-board-nuttx`,
# and the threadx family similarly — so a board's flavour is NOT decided by its
# own manifest alone. NuttX is the case that proves it: the qemu board enables
# no `std` itself, but the base board it links does, and NuttX genuinely
# compiles the standard library from source via `build-std`. Reading only the
# own-manifest reported NuttX as `no_std`, which is wrong.
BOARD_DEP_RE = re.compile(r'^\s*(nros-board-[a-z0-9-]+)\s*=')


def parse_registry(text):
    """Minimal `[[board]]` reader — mirrors scripts/check-board-tiers.py."""
    entries, cur = [], None
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("#") or not line:
            continue
        if line == "[[board]]":
            cur = {}
            entries.append(cur)
            continue
        if line.startswith("["):
            cur = None          # another table (`[[probe]]`, phase-522 W2)
            continue
        if cur is None:
            continue
        m = re.match(r'^([a-z_]+)\s*=\s*(.+)$', line)
        if not m:
            continue
        key, val = m.group(1), m.group(2).strip()
        if val.startswith("["):
            cur[key] = re.findall(r'"([^"]*)"', val)
        elif val.startswith('"'):
            cur[key] = val.strip('"')
        else:
            cur[key] = val.rstrip(",")
    return entries


def _read_manifest(crate):
    m = BOARDS_DIR / crate / "Cargo.toml"
    return m.read_text(errors="replace") if m.is_file() else None


# An unconditional `#![no_std]` at the crate root. `cfg_attr(.., no_std)` is a
# crate that CAN be std, which this gate treats as std (the safe direction).
NO_STD_ROOT_RE = re.compile(r'^#!\[no_std\]', re.M)
SECTION_RE = re.compile(r'^\s*\[([^\]]+)\]')


def _root_is_std(crate):
    """The board's own crate root links `std` (no unconditional `#![no_std]`)."""
    lib = BOARDS_DIR / crate / "src" / "lib.rs"
    if not lib.is_file():
        return False
    return NO_STD_ROOT_RE.search(lib.read_text(errors="replace")) is None


def board_flavour(crate, _seen=None):
    """`std` / `no_std` / None (manifest unreadable), following board deps.

    Cycle-safe: `nros-board-nuttx` and `nros-board-nuttx-qemu` depend on each
    other (feature-gated in both directions), as do the threadx pair, so a naive
    walk loops.

    Over-approximates toward `std`: a board that MIGHT link a std board counts
    as std. That is the safe direction — it keeps a doubtful board OUT of the
    no_std lane rather than silently admitting a std image into it.
    """
    seen = _seen if _seen is not None else set()
    if crate in seen:
        return "no_std"  # cycle: contributes nothing on its own
    seen.add(crate)
    text = _read_manifest(crate)
    if text is None:
        return None
    # The ROOT check is the served board's own, not its dependencies': a
    # dependency's root is a library compiled into an image whose root decides,
    # and a support crate's `cfg_attr(not(std), no_std)` (`nros-board-facts`)
    # would otherwise read every board as std.
    if _seen is None and _root_is_std(crate):
        return "std"
    deps = []
    section = ""
    for line in text.splitlines():
        if line.strip().startswith("#"):
            continue
        sm = SECTION_RE.match(line)
        if sm:
            section = sm.group(1)
            continue
        # A build-dependency is compiled for the HOST build script and never
        # linked into the image, so it says nothing about the image's flavour
        # (`nros-board-threadx-port-riscv64` is one: a `std` build helper).
        if section.endswith("build-dependencies"):
            continue
        if STD_DEP_RE.match(line):
            return "std"
        m = BOARD_DEP_RE.match(line)
        if m and m.group(1) != crate:
            deps.append(m.group(1))
    for d in deps:
        if board_flavour(d, seen) == "std":
            return "std"
    return "no_std"


def _is_declarative(crate):
    """A board that ships a descriptor and no Rust crate.

    phase-370 — boards come in two shapes, and `check-board-tiers` says so in
    as many words: "crate boards (`Cargo.toml`) and declarative ones
    (`nros-board.toml`, e.g. posix/zephyr)". This gate assumed the first shape
    for every registry row, so the first declarative row to carry a
    `matrix_platform` — `nros-board-freertos-posix` — was reported as naming an
    unreadable crate, which is a true statement about a file that is not
    supposed to exist.

    A declarative board has no Rust crate, so it has no Rust std/no_std flavour
    to partition on and is excluded rather than guessed at. Its images still get
    a flavour, but from `nros_feature_set` at configure time, which is a
    different question than the one this gate asks.
    """
    return (BOARDS_DIR / crate / "nros-board.toml").is_file()


def derive():
    """platform -> {flavour: [crates]}, plus rows whose crate is unreadable."""
    rows = parse_registry(REGISTRY.read_text())
    by_platform, unreadable, declarative, external, unstated = {}, [], [], [], []
    for r in rows:
        platform = r.get("matrix_platform")
        crate = r.get("crate")
        if not platform or not crate:
            continue  # `infra` rows carry no platform, by design
        fl = board_flavour(crate)
        if fl is None and r.get("external"):
            # phase-542 W0.2 (user ruling 2026-11-07): the board package is in
            # someone else's tree, so the row states its flavour and this gate
            # checks the stated value like any read one. A missing or unknown
            # value fails, so an external row cannot slip the gate.
            fl = r.get("flavour")
            if fl not in ("std", "no_std"):
                unstated.append((crate, platform))
                continue
            external.append((crate, platform, fl))
        if fl is None:
            if _is_declarative(crate):
                declarative.append((crate, platform))
            else:
                unreadable.append((crate, platform))
            continue
        by_platform.setdefault(platform, {}).setdefault(fl, []).append(crate)
    return by_platform, unreadable, declarative, external, unstated


def main():
    by_platform, unreadable, declarative, external, unstated = derive()

    if "--print" in sys.argv:
        for platform in sorted(by_platform):
            flavours = by_platform[platform]
            # An ambiguous platform prints nothing: the gate below fails, and a
            # consumer must not silently pick one side.
            if len(flavours) == 1:
                print(f"{platform}\t{next(iter(flavours))}")
        return 0

    width = max([len(p) for p in by_platform] + [len("platform")])
    print(f"{'platform':<{width}}  flavour   boards")
    for platform in sorted(by_platform):
        flavours = by_platform[platform]
        fl = "/".join(sorted(flavours)) if len(flavours) > 1 else next(iter(flavours))
        crates = ", ".join(sorted(c for cs in flavours.values() for c in cs))
        print(f"{platform:<{width}}  {fl:<8}  {crates}")

    rc = 0
    mixed = {p: f for p, f in by_platform.items() if len(f) > 1}
    if mixed:
        print("\n[FAIL] platform(s) served by boards of BOTH flavours:", file=sys.stderr)
        for p, f in sorted(mixed.items()):
            for fl, crates in sorted(f.items()):
                print(f"    {p}: {fl} <- {', '.join(sorted(crates))}", file=sys.stderr)
        print(
            "\n  A lane keyed on the platform would mix std and no_std images in one\n"
            "  run. Split the platform, or move the odd board to its own.",
            file=sys.stderr,
        )
        rc = 1
    if unreadable:
        print(f"\n[FAIL] {len(unreadable)} registry row(s) name an unreadable crate:", file=sys.stderr)
        for crate, platform in unreadable:
            print(f"    {crate} (platform {platform}) — no packages/boards/{crate}/Cargo.toml", file=sys.stderr)
        rc = 1
    if unstated:
        print(f"\n[FAIL] {len(unstated)} external row(s) state no valid flavour:", file=sys.stderr)
        for crate, platform in unstated:
            print(f"    {crate} (platform {platform}) — set `flavour = \"std\"` or "
                  f"`\"no_std\"` on its registry row", file=sys.stderr)
        rc = 1
    if rc == 0:
        note = ""
        if external:
            names = ", ".join(f"{c} ({p}, {f})" for c, p, f in sorted(external))
            note += (
                f"\n  {len(external)} external board(s) state their flavour on the "
                f"registry row: {names}"
            )
        if declarative:
            names = ", ".join(f"{c} ({p})" for c, p in sorted(declarative))
            note += (
                f"\n  {len(declarative)} declarative board(s) carry no Rust crate and so no "
                f"flavour to partition: {names}"
            )
        print(
            f"\nflavour lanes: OK ({len(by_platform)} platform(s), each one flavour){note}"
        )
    return rc


if __name__ == "__main__":
    sys.exit(main())
