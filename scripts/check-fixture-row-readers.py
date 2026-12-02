#!/usr/bin/env python3
"""check-fixture-row-readers -- every reader of `examples/fixtures.toml` rows
goes through the manifest reader's derivation.

Since phase-577 W7 the file is not the whole set of rows: the board examples'
`[[workspace_fixture]]` rows are DERIVED from the board packages
(`fixtures-manifest.py`'s `board_example_rows`), and a generated cmake image's
`build_subdir` is the CLI's answer, filled in at load. A reader that parses the
file itself sees neither. Re-cut 6's tier 2 nightly went red on exactly that:
`nros_tests::fixtures::baked_locator` parsed the file and reported "no row" for
a board example.

The readers to use:

- Python: `scripts/lib/fixture_rows.py` (`load_manifest`) for the document
  with its derived rows, or `fixtures-manifest.py`'s own loaders;
- Rust: `nros_tests::fixtures::baked_locator::{resolved_row, resolved_rows}`,
  or the `fixtures-manifest.py` subcommands (`row`, `coords`,
  `list-workspaces`);
- anything else: `fixtures-manifest.py row [--id ID]` (JSON lines).

A file that reads the manifest RAW is refused unless `EXEMPT` names it with
the reason its answer cannot depend on a derived row. A reading is a read call
(`open`, `read_text`, `read_to_string`, `read_doc`, `tomllib.load[s]`, `fs::read`)
on a line that names `fixtures.toml`, or names a variable assigned from an
expression that does.

    check-fixture-row-readers.py [--self-test]
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# The readers that ARE the derivation.
OWNERS = {
    "scripts/build/fixtures-manifest.py",
    "scripts/lib/fixture_rows.py",
}

# file -> why its answer cannot depend on a derived row or field.
EXEMPT: dict[str, str] = {
    "scripts/ci/pr-release-scope.py":
        "compares the AUTHORED rows of two revisions raw (the base is a git blob the loader cannot "
        "read in place); derived rows are covered by comparing their generator tables, and every "
        "row it classifies comes through fixtures-manifest.py's loaders",
    "scripts/check-board-registry.py":
        "scans the `NROS_BOARD = \"...\"` env values authored rows write; a derived row writes none",
    "scripts/check-board-tiers.py":
        "its raw read is the same `NROS_BOARD` scan; its west boards come through fixture_rows",
    "scripts/gen-board-support.py":
        "its raw read is the same `NROS_BOARD` scan; its west boards come through fixture_rows",
    "scripts/check-example-platform-not-shadowed.py":
        "scans the C/C++ leaves' CMakeLists; every derived row is a Rust example",
    "scripts/check-executor-backing-arena-pairing.py":
        "reads `[[fixture]]` rows only; the derivation adds `[[workspace_fixture]]` rows",
    "scripts/check-zephyr-west-downstream.py":
        "reads `[[compile_check_fixture]]` rows only; the derivation adds none",
    "scripts/check-fixture-cmake-build-dirs.py":
        "the derivation's own gate: its self-test plants a hand-written field into the authored text",
    "scripts/gen-board-examples.py":
        "reads `[board_example_lanes]` / `[board_example_no_lane]`, the derivation's own inputs",
    "scripts/check/check-example-platform-names.py":
        "collects authored platform spellings; a derived row's platform must be one already (its lane)",
    "packages/testing/nros-tests/tests/lane_build_covers_run.rs":
        "its probe calls fixtures-manifest.py's own `load()` (the derivation's loader)",
    "scripts/check-interop-verdicts.py":
        "its raw read narrows board-runner interop leaves (authored rows); its row reads use fixture_rows",
}

READ = re.compile(
    r"\bload\(|\bopen\(|\.read_text\(|read_to_string\(|\bread_doc\(|tomllib\.loads?\(|\btoml\.loads?\(|fs::read\("
)
ASSIGN = re.compile(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*(?::[^=]*)?=[^=].*fixtures\.toml")


WRITE = re.compile(r"""open\([^)]*,\s*["'][wa]""")
LOADER = re.compile(r"load_manifest|loads_manifest|resolved_rows?\(|fixtures-manifest")


def raw_reads(text: str) -> list[int]:
    """1-based lines that read the manifest raw."""
    names = {
        m.group(1)
        for m in ASSIGN.finditer(text)
        if not LOADER.search(m.group(0))
    }
    hits = []
    for n, line in enumerate(text.splitlines(), 1):
        if not READ.search(line) or WRITE.search(line) or LOADER.search(line):
            continue
        if "fixtures.toml" in line or any(re.search(rf"\b{re.escape(v)}\b", line) for v in names):
            hits.append(n)
    return hits


def candidates() -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--", "scripts/*.py", "scripts/**/*.py",
         "packages/testing/**/*.rs"],
        check=True, capture_output=True, text=True,
    ).stdout.split()
    return sorted(set(out))


def check() -> int:
    bad = []
    stale = set(EXEMPT)
    for rel in candidates():
        if rel in OWNERS or rel == "scripts/check-fixture-row-readers.py":
            continue
        try:
            text = (ROOT / rel).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        if "fixtures.toml" not in text:
            continue
        hits = raw_reads(text)
        if not hits:
            continue
        stale.discard(rel)
        if rel in EXEMPT:
            continue
        bad.append(f"{rel}:{hits[0]}")
    if bad:
        print("check-fixture-row-readers: FAIL -- examples/fixtures.toml read RAW, so the rows")
        print("derived from the board packages (and derived fields) are invisible here:")
        for b in bad:
            print(f"  - {b}")
        print("Read rows through scripts/lib/fixture_rows.py (Python), "
              "nros_tests::fixtures::baked_locator::resolved_row[s] (Rust), or")
        print("`fixtures-manifest.py row [--id ID]`. A reader whose answer cannot depend on a")
        print("derived row goes in EXEMPT with that reason.")
        return 1
    if stale:
        print("check-fixture-row-readers: FAIL -- EXEMPT names a file that no longer reads raw:")
        for s in sorted(stale):
            print(f"  - {s}")
        return 1
    print(f"check-fixture-row-readers: OK ({len(EXEMPT)} exemption(s), each with its reason)")
    return 0


def self_test() -> int:
    ok = True
    cases = [
        ("direct", 'doc = tomllib.load(open("examples/fixtures.toml", "rb"))\n', [1]),
        ("through a name", 'MANIFEST = ROOT / "examples/fixtures.toml"\nx = MANIFEST.read_text()\n', [2]),
        ("rust", 'let t = std::fs::read_to_string(root.join("examples/fixtures.toml"));\n', [1]),
        ("the loader", 'doc = fixture_rows.load_manifest(ROOT / "examples/fixtures.toml")\n', []),
        ("a mention", '# examples/fixtures.toml rows are derived\n', []),
        ("a self-test writing one", 'with open(fixtures, "w") as fh:  # examples/fixtures.toml\n', []),
    ]
    for name, text, want in cases:
        got = raw_reads(text)
        if got != want:
            print(f"check-fixture-row-readers: self-test `{name}`: got {got}, want {want}")
            ok = False
    if ok:
        print("check-fixture-row-readers: self-test OK")
    return 0 if ok else 1


if __name__ == "__main__":
    if "--self-test" in sys.argv[1:]:
        sys.exit(self_test())
    rc = self_test()
    sys.exit(rc or check())
