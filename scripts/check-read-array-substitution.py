#!/usr/bin/env python3
"""`read -a X <<<"$(producer)"` keeps only the producer's FIRST line.  Issue 3092.

    read -ra nx <<<"$(nros_cargo_nextest_args)"

`read` stops at the first newline, so a producer that prints one word per
line (`nros_cargo_nextest_args` prints `--cargo-profile`, then the profile,
then `--locked`) hands the array its first line alone. `just ci quick` then ran
`cargo nextest run --cargo-profile` with no value, and nextest refused it. The
here-string hides the shape: it reads like "split this output into words".

THE FIX. For a producer that prints one item per line, keep its status and
split on lines:

    if ! out="$(producer)"; then ...; fi
    mapfile -t arr <<<"$out"

For one whose output is ONE line of space-separated words by contract, state
the contract where it is read, and the site is exempt:

    # read-a-one-line: `nros dev profile args` prints the flags on ONE line.
    read -r -a profile <<<"$(nros_cargo_profile_arg_string)"

The marker goes on the `read` line or on the comment line right above it.

WHAT IS NOT CHECKED. `read -a X <<<"$var"` reads a variable, and what the
variable holds is set elsewhere, where no line-local rule can see it. Only a
command substitution written straight into the here-string is refused.

Buildless, tracked shell files only (issue 1249's file set), self-tests first.
Sweep: git grep -nE 'read .*-[a-z]*a.*<<< *"?\\$\\(' -- just justfile scripts .githooks .github
"""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MARKER = "read-a-one-line:"

# `read`, an option cluster holding `a` (`-a`, `-ra`, `-r -a`), then a
# here-string whose word starts with a command substitution.
SITE = re.compile(
    r"(?:^|[\s;&|(])read\s+(?:-[A-Za-z]+\s+)*-[A-Za-z]*a[A-Za-z]*\s+(?:-[A-Za-z]+\s+)*"
    r"[A-Za-z_][A-Za-z0-9_]*\s*<<<\s*\"?\$\("
)


def tracked_shell() -> list[str]:
    """The file set issue 1249's gate reads, from its one spelling."""
    spec = importlib.util.spec_from_file_location(
        "set_e_gate", ROOT / "scripts" / "check-set-e-bare-assignment.py")
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod.tracked_shell()


def scan_text(text: str) -> list[tuple[int, str]]:
    """Every unmarked site: (1-based line, the line's text)."""
    lines = text.splitlines()
    found: list[tuple[int, str]] = []
    for i, line in enumerate(lines):
        if line.lstrip().startswith("#") or not SITE.search(line):
            continue
        if MARKER in line:
            continue
        prev = lines[i - 1].strip() if i > 0 else ""
        if prev.startswith("#") and MARKER in prev:
            continue
        found.append((i + 1, line.strip()))
    return found


CASES = [
    ('read -ra nx <<<"$(nros_cargo_nextest_args)"\n', 1, "the issue-3092 site"),
    ('    read -r -a p <<< "$(producer)"\n', 1, "split options, spaced here-string"),
    ("IFS=, read -ra p <<<$(producer)\n", 1, "unquoted substitution"),
    ('# read-a-one-line: one line by contract\nread -ra p <<<"$(p)"\n', 0,
     "marker on the line above"),
    ('read -ra p <<<"$(p)"  # read-a-one-line: one line\n', 0, "marker on the line"),
    ('read -ra p <<<"$var"\n', 0, "a variable is out of scope"),
    ('read -r line <<<"$(p)"\n', 0, "a scalar read is out of scope"),
    ('mapfile -t p <<<"$out"\n', 0, "mapfile is the fix"),
    ('# read -ra p <<<"$(p)"\n', 0, "a comment"),
    ('x=1; read -ra p <<<"$(p)"\n', 1, "after a semicolon"),
    ('# unrelated comment\nread -ra p <<<"$(p)"\n', 1, "a comment without the marker"),
]


def self_test() -> list[str]:
    problems = []
    for text, want, what in CASES:
        got = len(scan_text(text))
        if got != want:
            problems.append(f"{what}: expected {want} site(s), found {got}")
    return problems


def main() -> int:
    problems = self_test()
    if problems:
        print("check-read-array-substitution: SELF-TEST FAILED -- the detector no "
              "longer recognises the shape it exists to find:", file=sys.stderr)
        for p in problems:
            print(f"  {p}", file=sys.stderr)
        return 1
    me = Path(__file__).resolve()
    sites: list[str] = []
    files = tracked_shell()
    for rel in files:
        path = ROOT / rel
        if path.resolve() == me:
            continue
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        sites += [f"  {rel}:{n}: {line}" for n, line in scan_text(text)]
    if sites:
        print("check-read-array-substitution: FAILED -- `read -a X <<<\"$(...)\"` keeps "
              "only the producer's first line (issue 3092):", file=sys.stderr)
        print("\n".join(sites), file=sys.stderr)
        print("\n  A producer that prints one item per line: capture it, then\n"
              "  `mapfile -t X <<<\"$out\"`. One that prints ONE line by contract: say\n"
              f"  so with a `# {MARKER} <why>` comment on or above the read.",
              file=sys.stderr)
        return 1
    print(f"check-read-array-substitution: OK -- no unmarked `read -a <<<\"$(...)\"` in "
          f"{len(files)} tracked shell file(s) (self-test: {len(CASES)} cases)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
