#!/usr/bin/env python3
"""check-image-host-paths — an image's LOADED bytes name no host path (GitHub #7713).

A firmware image used to carry the absolute paths of the files it was built
from: Rust panic `Location`s and C `__FILE__`, which name the nano-ros
checkout, `$CARGO_HOME/registry/src/...` and the store's `sources/` trees. So
one tree built on two hosts gave two images, each naming its builder. The
build now maps every such prefix to a stable name (`builder::path_maps` in the
CLI, `_nros_stack_floor_path_map` in cmake); this checks the result.

    check-image-host-paths.py <elf>...        fail listing every leak
    check-image-host-paths.py --self-test     the checker against planted ELFs

Only the sections the image LOADS are read (`SHF_ALLOC`, not `SHT_NOBITS`):
debug info and symbol names never reach the target, and C keeps its real
paths in DWARF on purpose (`-fmacro-prefix-map` rewrites `__FILE__` only, so
the stack-floor walk reads `.su` and DWARF paths as written).

What counts as a host path, each derived here and each replaceable:

  --checkout DIR   the nano-ros checkout (default: the one holding this script)
  --home DIR       $HOME
  --cargo-home DIR $CARGO_HOME, else $HOME/.cargo
  --store DIR      the store root ($NROS_HOME, else $HOME/.nros; the rule is
                   `scripts/lib/index_tool.py`'s `store_root`)
  --needle TEXT    any other string that must not appear (repeatable)

Each path is matched as given and as its realpath. `--allow REGEX` ignores a
matching string (repeatable). By default the rust-src tree of a `build-std`
image is allowed (`/lib/rustlib/src/rust/`): the toolchain's own library is
not a prefix #7713 maps, and the issue rules the prebuilt `core`'s paths out
of scope. `--no-default-allow` drops that.

The rule a gate keeps (GL-0026): no ELF, an unreadable one, or one this
parser cannot read FAILS. It never passes on a precondition it lacks, and the
self-test fails, rather than skipping, on a host with no C compiler.

To run it over built fixtures on a gate host, name their images:

    scripts/check/check-image-host-paths.py build/*/zephyr/zephyr.elf \\
        target/*/*/release/<bin>
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))

SHF_ALLOC = 0x2
SHT_NOBITS = 8
MIN_STRING = 4
DEFAULT_ALLOW = [r"/lib/rustlib/src/rust/"]


class ElfError(Exception):
    pass


def loaded_sections(data: bytes) -> list[tuple[str, bytes]]:
    """(name, bytes) of every section an ELF loads: SHF_ALLOC, not NOBITS."""
    if data[:4] != b"\x7fELF":
        raise ElfError("not an ELF file")
    cls, enc = data[4], data[5]
    if cls not in (1, 2) or enc not in (1, 2):
        raise ElfError(f"unknown ELF class {cls} or encoding {enc}")
    e = "<" if enc == 1 else ">"
    try:
        if cls == 1:
            (shoff,) = struct.unpack_from(e + "I", data, 0x20)
            shentsize, shnum, shstrndx = struct.unpack_from(e + "HHH", data, 0x2E)
            fmt = e + "IIIIIIIIII"
        else:
            (shoff,) = struct.unpack_from(e + "Q", data, 0x28)
            shentsize, shnum, shstrndx = struct.unpack_from(e + "HHH", data, 0x3A)
            fmt = e + "IIQQQQIIQQ"
        if shoff == 0 or shnum == 0:
            raise ElfError("no section headers")
        heads = []
        for i in range(shnum):
            (name, typ, flags, _addr, off, size, _link, _info, _al, _es) = (
                struct.unpack_from(fmt, data, shoff + i * shentsize)
            )
            heads.append((name, typ, flags, off, size))
        _, _, _, stroff, strsize = heads[shstrndx]
        strtab = data[stroff : stroff + strsize]
    except (struct.error, IndexError) as err:
        raise ElfError(f"truncated section headers ({err})") from err

    def name_of(off: int) -> str:
        end = strtab.find(b"\0", off)
        return strtab[off : end if end >= 0 else None].decode("latin-1")

    out = []
    for name, typ, flags, off, size in heads:
        if flags & SHF_ALLOC and typ != SHT_NOBITS and size:
            if off + size > len(data):
                raise ElfError(f"section {name_of(name)} runs past the end of the file")
            out.append((name_of(name), data[off : off + size]))
    return out


def strings(blob: bytes):
    """Printable runs of at least MIN_STRING bytes."""
    for m in re.finditer(rb"[\x20-\x7e]{%d,}" % MIN_STRING, blob):
        yield m.group().decode("ascii")


def needles_for(args) -> list[str]:
    """Every host path the image may not name, as given and as realpath."""
    import index_tool

    raw: list[str] = []
    home = args.home if args.home is not None else os.environ.get("HOME", "")
    if args.checkout is not None:
        raw.append(args.checkout)
    else:
        raw.append(str(ROOT))
    if home:
        raw.append(home)
    cargo = args.cargo_home
    if cargo is None:
        cargo = os.environ.get("CARGO_HOME") or (
            os.path.join(home, ".cargo") if home else ""
        )
    if cargo:
        raw.append(cargo)
    store = args.store if args.store is not None else str(index_tool.store_root())
    if store:
        raw.append(store)
    raw += args.needle
    out: list[str] = []
    for p in raw:
        p = p.rstrip("/") if p not in ("/", "") else p
        if len(p) < 2:
            continue
        for v in (p, os.path.realpath(p)):
            if v not in out:
                out.append(v)
    return out


def check(paths: list[str], needles: list[str], allow: list[str]) -> int:
    if not paths:
        print(
            "check-image-host-paths: FAIL -- no ELF named; a check with nothing "
            "to read is not a pass (GL-0026)"
        )
        return 1
    if not needles:
        print("check-image-host-paths: FAIL -- no host path to look for")
        return 1
    allow_re = [re.compile(a) for a in allow]
    failures = 0
    for path in paths:
        try:
            data = Path(path).read_bytes()
            sections = loaded_sections(data)
        except (OSError, ElfError) as err:
            print(f"check-image-host-paths: FAIL -- {path}: {err}")
            failures += 1
            continue
        leaks: dict[str, list[str]] = {}
        allowed = 0
        for name, blob in sections:
            for s in strings(blob):
                if not any(n in s for n in needles):
                    continue
                if any(a.search(s) for a in allow_re):
                    allowed += 1
                    continue
                leaks.setdefault(name, []).append(s)
        if leaks:
            n = sum(len(v) for v in leaks.values())
            print(
                f"check-image-host-paths: FAIL -- {path}: {n} host path(s) in loaded bytes"
            )
            for name, found in leaks.items():
                for s in found:
                    print(f"  {name}: {s}")
            failures += 1
        else:
            note = f" ({allowed} allowed by --allow)" if allowed else ""
            print(
                f"check-image-host-paths: ok -- {path}: {len(sections)} loaded "
                f"section(s), no host path{note}"
            )
    return 1 if failures else 0


# --- self-test ---------------------------------------------------------------


def _cc() -> str | None:
    for c in (os.environ.get("CC"), "cc", "gcc", "clang"):
        if c and shutil.which(c):
            return c
    return None


def self_test() -> int:
    cc = _cc()
    if cc is None:
        print(
            "check-image-host-paths self-test: FAIL -- no C compiler (CC, cc, gcc, "
            "clang) to build the planted images; an unmet precondition is a "
            "failure (GL-0026)"
        )
        return 1
    failures = 0
    scratch_root = ROOT / "tmp"
    scratch_root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(
        prefix="image-host-paths-", dir=scratch_root
    ) as tmp:
        host = os.path.join(tmp, "host", "planted-checkout")
        os.makedirs(host)
        src = os.path.join(host, "f.c")
        with open(src, "w") as fh:
            fh.write(
                "const char *where(void) { return __FILE__; }\n"
                "int answer(void) { return 42; }\n"
            )
        clean_src = os.path.join(host, "g.c")
        with open(clean_src, "w") as fh:
            fh.write("int answer(void) { return 42; }\n")

        def build(out: str, source: str, *flags: str) -> str:
            obj = os.path.join(tmp, out)
            r = subprocess.run(
                [cc, "-c", "-g", "-O1", *flags, source, "-o", obj],
                capture_output=True,
                text=True,
                check=False,
            )
            if r.returncode != 0:
                raise SystemExit(f"self-test: {cc} failed: {r.stderr}")
            return obj

        cases = [
            # (what, object, expected rc)
            ("__FILE__ names the host path", build("leak.o", src), 1),
            (
                "-fmacro-prefix-map rewrites __FILE__",
                build("mapped.o", src, f"-fmacro-prefix-map={host}=/nano-ros"),
                0,
            ),
            # DWARF names the source's directory, in a section the image does
            # not load: never a finding.
            ("a path in debug info only", build("debug.o", clean_src), 0),
        ]
        needles = [host]
        for what, obj, want in cases:
            with open(os.devnull, "w") as quiet:
                saved = sys.stdout
                sys.stdout = quiet
                try:
                    got = check([obj], needles, [])
                finally:
                    sys.stdout = saved
            if got != want:
                print(f"self-test: FAIL -- {what}: rc {got}, expected {want}")
                failures += 1
        # An allowed string is not a finding.
        with open(os.devnull, "w") as quiet:
            saved = sys.stdout
            sys.stdout = quiet
            try:
                got = check([cases[0][1]], needles, [re.escape(host)])
                none = check([], needles, [])
                not_elf = check([src], needles, [])
            finally:
                sys.stdout = saved
        if got != 0:
            print("self-test: FAIL -- an --allow match was still reported")
            failures += 1
        if none != 1:
            print("self-test: FAIL -- no ELF passed")
            failures += 1
        if not_elf != 1:
            print("self-test: FAIL -- a non-ELF file passed")
            failures += 1
    if failures:
        return 1
    print("check-image-host-paths self-test: ok")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("elf", nargs="*")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--checkout")
    ap.add_argument("--home")
    ap.add_argument("--cargo-home")
    ap.add_argument("--store")
    ap.add_argument("--needle", action="append", default=[])
    ap.add_argument("--allow", action="append", default=[])
    ap.add_argument("--no-default-allow", action="store_true")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()
    allow = ([] if args.no_default_allow else list(DEFAULT_ALLOW)) + args.allow
    return check(args.elf, needles_for(args), allow)


if __name__ == "__main__":
    sys.exit(main())
