#!/usr/bin/env python3
"""Every nros-rmw-cffi integration test takes the crate's one serial guard.

Issue #6376: each `packages/rmw/cffi/tests/*.rs` file is ONE process, and
plain `cargo test` runs its tests on parallel threads. They register backends
under a process-global name and count calls in file-level statics, so two
tests at once corrupt each other's state: a red that moves between tests and
passes alone. nextest runs one process per test, so no lane ever saw it. Five
files had a per-file GUARD that some of their tests did not take.

The rule: the first statement of every `#[test]` function is
`let _serial = common::serial();` (tests/common/mod.rs). A test without it is
refused here, by name.

Usage:
    python3 scripts/check/check-cffi-tests-serial.py
    python3 scripts/check/check-cffi-tests-serial.py --self-test
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
TESTS = REPO / "packages" / "rmw" / "cffi" / "tests"
GUARD = "let _serial = common::serial();"
FN_RE = re.compile(r"^\s*(pub\s+)?(async\s+)?fn\s+(\w+)")


def findings(text: str) -> list[tuple[int, str]]:
    """(line, fn name) of each #[test] whose body does not open with GUARD."""
    lines = text.splitlines()
    out = []
    i = 0
    while i < len(lines):
        if lines[i].strip() != "#[test]":
            i += 1
            continue
        j = i + 1
        while j < len(lines) and not FN_RE.match(lines[j]):
            j += 1
        if j == len(lines):
            out.append((i + 1, "<#[test] with no fn>"))
            break
        name = FN_RE.match(lines[j]).group(3)
        k = j
        while k < len(lines) and not lines[k].rstrip().endswith("{"):
            k += 1
        body = next((l.strip() for l in lines[k + 1:] if l.strip()), "")
        if body != GUARD:
            out.append((j + 1, name))
        i = k + 1
    return out


def self_test() -> int:
    good = "#[test]\nfn a() {\n    let _serial = common::serial();\n    x();\n}\n"
    bad = "#[test]\nfn b() {\n    x();\n    let _serial = common::serial();\n}\n"
    multi = ("#[test]\n#[should_panic]\nfn c(\n) -> Result<(), ()> {\n"
             "    let _serial = common::serial();\n    Ok(())\n}\n")
    ok = (findings(good) == [] and findings(bad) == [(2, "b")]
          and findings(multi) == [])
    print(f"check-cffi-tests-serial self-test: {'OK' if ok else 'FAIL'}")
    return 0 if ok else 1


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        return self_test()
    if self_test() != 0:
        return 1
    bad = []
    count = 0
    for f in sorted(TESTS.glob("*.rs")):
        text = f.read_text()
        count += text.count("#[test]")
        bad += [(f, n, name) for n, name in findings(text)]
    if bad:
        print(f"check-cffi-tests-serial: FAIL - {len(bad)} test(s) without the serial guard:")
        for f, n, name in bad:
            print(f"    {f.relative_to(REPO)}:{n}: {name}")
        print(f"  Open each with `{GUARD}` (tests/common/mod.rs, issue #6376):")
        print("  the tests in one binary share process-global state.")
        return 1
    if count == 0:
        print("check-cffi-tests-serial: FAIL - found no #[test] at all; the path moved?")
        return 1
    print(f"check-cffi-tests-serial: OK - all {count} tests take the serial guard.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
