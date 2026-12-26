#!/usr/bin/env python3
"""GitHub #6730 -- every platform port says how the C library's heap is locked.

newlib ships a `__malloc_lock` (and `__retarget_lock_*`) that does nothing and
expects the RTOS port to replace it. A port that does not still compiles, links
and mostly runs: two tasks inside `malloc` / `free` corrupt the free lists at
some later time, in some other task. ThreadX was fixed for it (issue 0680) and
FreeRTOS was not, because nothing asked the next port the question.

THE RULE. `PORTS` has one row per `packages/platform/nros-platform-*` port
crate that has C or Rust sources of its own for a target, and one per ThreadX
board directory, since ThreadX's lock lives with the board that picks the C
library. A row is either

  * `Lock(file, names)`: each name is DEFINED in that file (comments do not
    count, and neither does a declaration), or
  * `Exempt(reason)`: why its C library's heap needs nothing from us.

A port or ThreadX board with no row fails, and so does a row whose directory
is gone.

On FreeRTOS the compiler and the linker check the rest: `platform.c` refuses a
C library it has no answer for, and its definitions are strong, so libc's
do-nothing pair cannot replace them without a duplicate-symbol error.
"""

from __future__ import annotations

import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import comments  # noqa: E402  a comment is not code


@dataclass(frozen=True)
class Lock:
    file: str
    names: tuple[str, ...]


@dataclass(frozen=True)
class Exempt:
    reason: str


HOST = "a host C library, whose malloc is thread-safe"
SINGLE = "one execution context: no task preempts another, and an ISR must not allocate"
NOT_A_PORT = "no target of its own: it carries no kernel and picks no C library"

PORTS: dict[str, Lock | Exempt] = {
    "packages/platform/nros-platform": Exempt(NOT_A_PORT),
    "packages/platform/nros-platform-api": Exempt(NOT_A_PORT),
    "packages/platform/nros-platform-cffi": Exempt(NOT_A_PORT),
    "packages/platform/nros-platform-critical-section": Exempt(NOT_A_PORT),
    "packages/platform/nros-platform-chibios": Exempt(
        "the board picks the C library and its malloc (ArduPilot brings its own), "
        "so the board owns the lock; the port allocates only through "
        "chHeapAlloc or the board's hook"
    ),
    "packages/platform/nros-platform-freertos": Lock(
        "packages/platform/nros-platform-freertos/src/platform.c",
        ("__malloc_lock", "__malloc_unlock"),
    ),
    "packages/platform/nros-platform-mps2-an385": Exempt(SINGLE),
    "packages/platform/nros-platform-stm32f4": Exempt(SINGLE),
    "packages/platform/nros-platform-nuttx": Exempt(
        "NuttX is its own C library, and its heap takes the kernel's mutex"
    ),
    "packages/platform/nros-platform-posix": Exempt(HOST),
    "packages/platform/nros-platform-threadx": Exempt(
        "the board picks the C library, so the board owns the lock: see its rows"
    ),
    "packages/platform/nros-platform-zephyr": Exempt(
        "Zephyr locks each C library it ships (lib/libc/*: __retarget_lock_* on "
        "k_mutex for newlib and picolibc, sys_mutex for its common malloc)"
    ),
    "packages/boards/nros-board-threadx": Exempt(
        "the generic ThreadX glue: the board overlay picks the C library"
    ),
    "packages/boards/nros-board-threadx-linux": Exempt(HOST),
    "packages/boards/nros-board-threadx-port-riscv64": Exempt(
        "the kernel port alone; nros-board-threadx-qemu-riscv64 links the C library"
    ),
    "packages/boards/nros-board-threadx-qemu-riscv64": Lock(
        "packages/boards/nros-board-threadx-qemu-riscv64/c/reent.c",
        ("__retarget_lock_acquire_recursive", "__retarget_lock_release_recursive"),
    ),
}

GLOBS = ("packages/platform/nros-platform*", "packages/boards/nros-board-threadx*")


def defines(text: str, name: str) -> bool:
    """`name(...)` followed by a body, in code."""
    code = comments.strip_comments(text, "c")
    return re.search(rf"\b{re.escape(name)}\s*\([^;{{}}]*\)\s*\{{", code) is not None


def tracked_dirs() -> set[str]:
    r = subprocess.run(
        ["git", "ls-files", *(g + "/*" for g in GLOBS)],
        cwd=REPO, capture_output=True, text=True, check=True,
    )
    return {"/".join(p.split("/")[:3]) for p in r.stdout.splitlines() if p}


def problems(dirs: set[str], ports: dict[str, Lock | Exempt], read) -> list[str]:
    out = [
        f"{d}: no row in PORTS; say how its C library's malloc is locked"
        for d in sorted(dirs - ports.keys())
    ]
    out += [f"{d}: a PORTS row for a directory that is gone" for d in sorted(ports.keys() - dirs)]
    for d, row in ports.items():
        if d not in dirs or isinstance(row, Exempt):
            continue
        text = read(row.file)
        if text is None:
            out.append(f"{d}: its lock file {row.file} does not exist")
            continue
        out += [f"{row.file}: does not define `{n}`" for n in row.names if not defines(text, n)]
    return out


def self_test() -> None:
    body = "void __malloc_lock(struct _reent *r) {\n    (void) r;\n}\n"
    ports = {"a": Lock("a/x.c", ("__malloc_lock",)), "b": Exempt("why")}
    assert problems({"a", "b"}, ports, lambda _: body) == []
    # A declaration, a comment and a call are not definitions.
    for text in (
        "void __malloc_lock(struct _reent *r);\n",
        "/* " + body.replace("\n", " ") + " */\n",
        "void f(void) { __malloc_lock(0); }\n",
    ):
        assert len(problems({"a", "b"}, ports, lambda _, t=text: t)) == 1, text
    assert "no row" in problems({"a", "b", "c"}, ports, lambda _: body)[0]
    assert "gone" in problems({"a"}, ports, lambda _: body)[0]
    assert "does not exist" in problems({"a", "b"}, ports, lambda _: None)[0]


def main(argv: list[str]) -> int:
    self_test()
    if "--self-test" in argv:
        print("check-libc-heap-lock: self-test ok")
        return 0

    def read(path: str) -> str | None:
        f = REPO / path
        return f.read_text() if f.is_file() else None

    found = problems(tracked_dirs(), PORTS, read)
    if found:
        print("check-libc-heap-lock: a port does not say how the C library's heap is locked")
        for f in found:
            print("  " + f)
        print(
            "  newlib's default malloc lock does nothing. Define the real one, or add an\n"
            "  Exempt row to PORTS in scripts/check/check-libc-heap-lock.py with the reason."
        )
        return 1
    locks = sum(isinstance(r, Lock) for r in PORTS.values())
    print(f"check-libc-heap-lock: {len(PORTS)} port(s), {locks} with a lock of ours, the rest exempt")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
