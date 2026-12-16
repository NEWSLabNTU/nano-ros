#!/usr/bin/env python3
"""check-semihosting-traps -- only a board package may execute a semihosting trap.

GitHub #6854. A semihosting call is a trap instruction that only a debugger or
an emulator answers. With none attached it faults, and the Thumb trap faults on
an Arm-state core even under an emulator. zpico.c printed its diagnostics that
way, so every FreeRTOS Cortex-R image on zenoh stopped at its first one. Shared
code reports through `nros_platform_log_write`, whose writer the board
registers; whether a semihosting host exists is the board's knowledge.

Scope: the C, C++, assembly and Rust sources of the shared packages. Not
`packages/boards/`, not `nros-platform-mps2-an385` (that port IS the QEMU
board's), and not the tests. A comment that names the trap is not a trap.

Buildless, ~0.2 s; self-tests its matcher on every run.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NAME = "check-semihosting-traps"
TRAP = re.compile(r"\bbkpt\b\s*#?\s*(?:0xab|171)\b|\bsvc\b\s*#?\s*(?:0x123456|0xab|171)\b"
                  r"|\bcortex_m_semihosting::|\bhe?printl?n?!\s*\(", re.I)
COMMENT = re.compile(r"/\*.*?\*/|//[^\n]*", re.S)
SHARED = ("packages/api/", "packages/core/", "packages/drivers/", "packages/platform/",
          "packages/rmw/")
BOARD_PORTS = ("packages/platform/nros-platform-mps2-an385/",)
SUFFIXES = (".c", ".h", ".cpp", ".hpp", ".cc", ".S", ".s", ".rs")


def in_scope(rel):
    return (rel.startswith(SHARED) and not rel.startswith(BOARD_PORTS)
            and rel.endswith(SUFFIXES) and "/tests/" not in rel)


def traps(text):
    """The line numbers of the traps in `text`, comments blanked."""
    text = COMMENT.sub(lambda m: re.sub(r"[^\n]", " ", m.group()), text)
    return [text.count("\n", 0, m.start()) + 1 for m in TRAP.finditer(text)]


def self_test():
    assert traps('__asm__ volatile("bkpt #0xAB" : : "r"(r0));') == [1]
    assert traps('a;\n"svc #0x123456\\n"') == [2]
    assert traps('core::arch::asm!("bkpt 0xab")') == [1]
    assert traps('cortex_m_semihosting::hprintln!("x");'), "the crate is the same trap"
    assert traps('hprintln!("x");') == [1]
    assert traps('/* bkpt #0xAB\n */\n// svc #0x123456\nx;') == [], "a comment is not a trap"
    assert traps('"bkpt #0"') == [], "a plain breakpoint is not a semihosting call"
    assert traps('eprintln!("x"); println!("y");') == []
    assert in_scope("packages/rmw/zenoh/zpico-sys/c/zpico/zpico.c")
    assert not in_scope("packages/boards/nros-board-freertos/c/freertos_hooks.c")
    assert not in_scope("packages/platform/nros-platform-mps2-an385/src/lib.rs")


def main():
    self_test()
    files = subprocess.run(["git", "-C", str(ROOT), "ls-files", *SHARED], capture_output=True,
                           text=True, check=True).stdout.splitlines()
    scanned, bad = 0, []
    for rel in filter(in_scope, files):
        path = ROOT / rel
        if not path.is_file():
            continue
        scanned += 1
        bad += ["%s:%d" % (rel, n) for n in traps(path.read_text(errors="ignore"))]
    if not scanned:
        print("%s: no shared source found, so nothing was checked" % NAME, file=sys.stderr)
        return 1
    if bad:
        print("%s: a semihosting trap in shared code faults on a target with no semihosting "
              "host:\n  %s\nReport through `nros_platform_log_write`, or move the code into the "
              "board package." % (NAME, "\n  ".join(bad)), file=sys.stderr)
        return 1
    print("%s: OK (%d shared sources)" % (NAME, scanned))
    return 0


if __name__ == "__main__":
    sys.exit(main())
