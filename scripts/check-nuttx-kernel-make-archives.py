#!/usr/bin/env python3
"""GitHub #6532 -- every NuttX kernel make takes its source archives from the store.

The NuttX kernel's make downloads source archives it needs (dtc, ...) unless
NUTTX_DL_DIR names a directory holding them and NUTTX_DL_OFFLINE=1 makes a
missing one an error. `scripts/nuttx/kernel-archives.sh`'s
`nros_nuttx_kernel_archives_env` sets both from the store. The first fix
reached `build-nuttx.sh` and `make-road-build.sh` and missed the
`nuttx-env-probe` fixture, which configures its own kernel tree and ran
`make -j` with neither set: an offline fixture build failed on
`curl: (6) Could not resolve host: github.com`.

A script builds a NuttX kernel when it uses the kernel-tree helpers
(`scripts/nuttx/own-tree.sh` or `scripts/nuttx/kconfig-frontend.sh`) AND runs
a building make (`make -j...` or `make ... pass2`). Every such tracked shell
script or `just` file must call `nros_nuttx_kernel_archives_env`. A script that
only cleans (`make distclean`) or configures (`make olddefconfig`) downloads
nothing and is not judged.

Reach limits, stated rather than silent: a kernel make reached without either
helper (a hand-written `cd $NUTTX_DIR && make`) is not seen; every in-tree
road goes through one of the two today. The `nros build` road runs
`build-nuttx.sh`, so it is covered through that script.

  check-nuttx-kernel-make-archives.py              # the gate (self-test first)
  check-nuttx-kernel-make-archives.py --self-test  # the negative control alone
"""

from __future__ import annotations

import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAME = "nuttx-kernel-make-archives"
HELPERS = re.compile(r"^[^#\n]*(?:own-tree|kconfig-frontend)\.sh\b", re.M)
BUILD_MAKE = re.compile(r"^[^#\n]*\bmake\b[^#\n]*(?:\s-j|\bpass2\b)", re.M)
ARCHIVES = re.compile(r"^[^#\n]*\bnros_nuttx_kernel_archives_env\b", re.M)
# The helpers themselves define the tree functions and run no kernel build.
EXEMPT = {
    "scripts/nuttx/own-tree.sh",
    "scripts/nuttx/kconfig-frontend.sh",
    "scripts/nuttx/kernel-archives.sh",
}


def judged(text: str) -> bool:
    return bool(HELPERS.search(text) and BUILD_MAKE.search(text))


def problems(root: Path, files: list[str]) -> list[str]:
    out = []
    for rel in files:
        if rel in EXEMPT or rel.startswith("third-party/"):
            continue
        try:
            text = (root / rel).read_text(errors="replace")
        except OSError:
            continue
        if judged(text) and not ARCHIVES.search(text):
            out.append(
                f"{rel}: builds a NuttX kernel (uses a kernel-tree helper and runs a "
                f"building make) without nros_nuttx_kernel_archives_env"
            )
    return out


def tracked(root: Path) -> list[str]:
    r = subprocess.run(
        ["git", "-C", str(root), "ls-files", "--", "*.sh", "*.just", "justfile"],
        capture_output=True, text=True, check=True,
    )
    return [l for l in r.stdout.splitlines() if l]


def self_test() -> int:
    bad = 0

    def check(what: str, cond: bool) -> None:
        nonlocal bad
        if not cond:
            print(f"{NAME} self-test FAIL: {what}", file=sys.stderr)
            bad += 1

    with tempfile.TemporaryDirectory() as d:
        r = Path(d)
        # The nuttx-env-probe shape before the fix.
        (r / "probe.sh").write_text(
            'source "$ROOT/scripts/nuttx/own-tree.sh"\n'
            '(cd "$kernel" && make olddefconfig)\n'
            '( cd "$kernel"; python3 watchdog.py -- \\\n        make -j"$(nproc)" )\n'
        )
        # The same with the helper called.
        (r / "fixed.sh").write_text(
            'source "$ROOT/scripts/nuttx/own-tree.sh"\n'
            'source "$ROOT/scripts/nuttx/kernel-archives.sh"\n'
            'nros_nuttx_kernel_archives_env "$NROS_CLI" || exit 1\n'
            'make -j"$(nproc)"\n'
        )
        # Clean-only: no building make.
        (r / "clean.sh").write_text(
            '. "$here/scripts/nuttx/kconfig-frontend.sh"\n(cd "$d" && make distclean)\n'
        )
        # A building make with no kernel-tree helper (a cargo frontends makefile).
        (r / "other.just").write_text('make -j "$n" -f "$makefile"\n')
        # The helper only in a comment does not count.
        (r / "comment.sh").write_text(
            'source "$ROOT/scripts/nuttx/kconfig-frontend.sh"\n'
            '# nros_nuttx_kernel_archives_env is called elsewhere\nmake -j4 pass2\n'
        )
        files = ["probe.sh", "fixed.sh", "clean.sh", "other.just", "comment.sh"]
        p = problems(r, files)
        check("a kernel make without the helper is refused (the probe's shape)",
              any(x.startswith("probe.sh:") for x in p))
        check("a kernel make with the helper passes",
              not any(x.startswith("fixed.sh:") for x in p))
        check("a clean-only script is not judged",
              not any(x.startswith("clean.sh:") for x in p))
        check("a make with no kernel-tree helper is not judged",
              not any(x.startswith("other.just:") for x in p))
        check("the helper named only in a comment does not count",
              any(x.startswith("comment.sh:") for x in p))
    if bad:
        print(f"{NAME} self-test: {bad} failed", file=sys.stderr)
        return 1
    print(f"{NAME} self-test: OK")
    return 0


def main(argv: list[str]) -> int:
    if self_test():
        return 1
    if argv[1:] == ["--self-test"]:
        return 0
    files = tracked(ROOT)
    found = problems(ROOT, files)
    if found:
        print(f"check-{NAME}: {len(found)} problem(s):", file=sys.stderr)
        for f in found:
            print(f"  - {f}", file=sys.stderr)
        print(
            "\n  A NuttX kernel make downloads its source archives unless NUTTX_DL_DIR\n"
            "  and NUTTX_DL_OFFLINE are set, so an offline build fails at the first\n"
            "  one. Source scripts/nuttx/kernel-archives.sh and call\n"
            '  `nros_nuttx_kernel_archives_env "$NROS_CLI" || exit 1` before the make.',
            file=sys.stderr,
        )
        return 1
    n = sum(1 for f in files if f not in EXEMPT and judged((ROOT / f).read_text(errors="replace")))
    print(f"check-{NAME}: OK ({n} script(s) build a NuttX kernel, each from the store's archives)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
