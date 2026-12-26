#!/usr/bin/env python3
"""lwIP's memory debug checks must COMPILE against the FreeRTOS family headers.

GitHub #7853. `nros_freertos_family_cc.h` defined `LWIP_PLATFORM_ASSERT(x)` by
pasting `x` into a string literal, which compiles only while every assert
message is a literal. lwIP's own overflow checks pass a variable
(`LWIP_ASSERT(errstr, 0)` in `mem.c` under `MEMP_OVERFLOW_CHECK`), so a user
debugging memory corruption on S32Z2 could not turn the checks on: the build
failed with `expected ')' before 'errstr'`. No lane builds with the checks on,
so nothing short of a user's build could see it.

This syntax-checks lwIP's `mem.c` and `memp.c` on the host, with
`MEMP_OVERFLOW_CHECK 2` and `MEMP_SANITY_CHECK 1` layered over a real in-tree
FreeRTOS board's `lwipopts.h`, through that board's `arch/cc.h` (which includes
the family's). The host compiler stands in for the cross one: the defect is in
the preprocessor, and `-fsyntax-only` reaches every assert site. The FreeRTOS
port headers come from the Cortex-M3 port, which a host compiler parses.

Its self-test compiles one TU that asserts with a non-literal message through
the family header, and requires the same TU to FAIL against the macro as it
was, so the gate can see the defect it exists for.

Exit 78 = cannot run here (no lwIP or FreeRTOS source, or no C compiler); the
just recipe turns that into a `nros_check_skip` entry instead of an OK.

Run:  python3 scripts/check/check-lwip-debug-checks-compile.py
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LWIP = ROOT / "third-party/freertos/lwip"
KERNEL = ROOT / "third-party/freertos/kernel"
FAMILY = ROOT / "packages/boards/nros-board-freertos/config"
BOARD = ROOT / "packages/boards/nros-board-mps2-an385-freertos/config"
TUS = ("src/core/mem.c", "src/core/memp.c")
DEBUG_CHECKS = {"MEMP_OVERFLOW_CHECK": "2", "MEMP_SANITY_CHECK": "1"}
FLAGS = ["-fsyntax-only", "-Werror=implicit-function-declaration"]
# The macro as it was before the fix, for the self-test's negative control.
PASTED = ('#define LWIP_PLATFORM_ASSERT(x) do { semihosting_write0("lwIP ASSERT: " x "\\n"); '
          'for (;;) {} } while (0)\n')
NON_LITERAL = ('#include "arch/cc.h"\n'
               'void probe(const char *msg) { if (!msg) LWIP_PLATFORM_ASSERT(msg); }\n')


def compiler() -> str | None:
    for cc in (os.environ.get("CC"), "gcc", "cc"):
        if cc and shutil.which(cc):
            return cc
    return None


def includes(opts_dir: Path) -> list[str]:
    return ["-I%s" % d for d in (
        opts_dir, BOARD, FAMILY, LWIP / "src/include", LWIP / "contrib/ports/freertos/include",
        KERNEL / "include", KERNEL / "portable/GCC/ARM_CM3")]


def run(cc: str, args: list[str]) -> tuple[bool, str]:
    try:
        r = subprocess.run([cc, *FLAGS, *args], capture_output=True, text=True, timeout=120)
    except (OSError, subprocess.SubprocessError) as exc:
        return False, "could not run %s: %s" % (cc, exc)
    return r.returncode == 0, (r.stderr or r.stdout).strip()


def self_test(cc: str, tmp: Path) -> list[str]:
    bad = []
    probe = tmp / "non_literal.c"
    probe.write_text(NON_LITERAL)
    ok, err = run(cc, [*includes(tmp), str(probe)])
    if not ok:
        bad.append("a non-literal assert message does not compile through the family "
                   "header:\n" + err)
    # Negative control: the same TU against the macro as it was must fail.
    old = tmp / "old"
    old.mkdir()
    family_cc = (FAMILY / "nros_freertos_family_cc.h").read_text()
    start = family_cc.index("#define LWIP_PLATFORM_ASSERT(x)")
    end = family_cc.index("while (0)", start) + len("while (0)")
    (old / "nros_freertos_family_cc.h").write_text(
        family_cc[:start] + PASTED + family_cc[end:])
    ok, _ = run(cc, ["-I%s" % old, *includes(tmp), str(probe)])
    if ok:
        bad.append("the self-test's negative control compiled: a pasted-literal "
                   "LWIP_PLATFORM_ASSERT accepted a variable, so this check cannot see "
                   "the defect")
    return bad


def main() -> int:
    missing = [str(p.relative_to(ROOT)) for p in (LWIP / TUS[0], KERNEL / "include/FreeRTOS.h")
               if not p.is_file()]
    if missing:
        print("lwip-debug-checks-compile: no source here (%s); run `git submodule update "
              "--init third-party/freertos/lwip third-party/freertos/kernel`"
              % ", ".join(missing))
        return 78
    cc = compiler()
    if cc is None:
        print("lwip-debug-checks-compile: no C compiler (gcc or cc) on PATH")
        return 78
    with tempfile.TemporaryDirectory(prefix="nros-lwip-debug-") as d:
        tmp = Path(d)
        opts = "".join("#undef %s\n#define %s %s\n" % (k, k, v) for k, v in DEBUG_CHECKS.items())
        (tmp / "lwipopts.h").write_text(
            '#include "%s"\n%s' % (BOARD / "lwipopts.h", opts))
        problems = self_test(cc, tmp)
        for tu in TUS:
            ok, err = run(cc, [*includes(tmp), str(LWIP / tu)])
            if not ok:
                problems.append("%s with %s:\n%s" % (
                    tu, ", ".join("%s %s" % kv for kv in DEBUG_CHECKS.items()), err))
    if problems:
        print("check-lwip-debug-checks-compile: FAILED", file=sys.stderr)
        for p in problems:
            print("  " + p.replace("\n", "\n    "), file=sys.stderr)
        return 1
    print("check-lwip-debug-checks-compile: OK — %s compile with %s through %s's arch/cc.h"
          % (", ".join(Path(t).name for t in TUS),
             ", ".join("%s %s" % kv for kv in DEBUG_CHECKS.items()),
             BOARD.parent.name))
    return 0


if __name__ == "__main__":
    sys.exit(main())
