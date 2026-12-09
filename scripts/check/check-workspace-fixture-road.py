#!/usr/bin/env python3
"""check-workspace-fixture-road — issue 2463.

A `[[workspace_fixture]]` row is built down the cargo road or the cmake road:
its authored `builder` (the record's 15th column) when it states one, else its
language. That decision is spelled in bash (`nros_ws_row_road`,
`scripts/lib/fixture-road.sh`, used by `workspace-fixtures-build.sh`) and in
Python (`row_road`, `scripts/build/workspace-fixture-units.py`, which groups the
rows into build units). The two drifted once: the bash copy tested the variable
it was assigning, so under `set -u` every row with no `builder` stopped at
`road: unbound variable` and built nothing, while the Python copy grouped those
rows correctly. No gate noticed, because `ci gate` builds no fixture.

This runs EVERY manifest row through both and fails on any disagreement. It
also runs a fixed table of the cases that matter (each language with no
builder, and an authored builder on each), so a manifest that happens to lack
a shape cannot hide a broken arm. The Rust twin
(`nros_tests::fixtures::migrated_leaf::road`) has a unit test over that same
table.

Issue 3163 -- the same road also picks where a row's
`.nros-workspace-fixture.<id>.inputsig` stamp lives (`nros_ws_row_stamp_dir`,
the same file): the fixture build wrote it by road while
`workspace-fixture-stale.sh` read it by LANGUAGE, so the six Rust rows on the
cmake road always read "missing" and stopped the tier-2 nightly at its
staleness check. So this also checks, for every row, that the stamp dir is the
row's artifact root (`row_artifact_root` in `fixtures-manifest.py`, what the
test-side resolver reads) or inside it, over a road x language table as well.

Buildless, about 0.5 s. It self-tests both comparisons on every run: a twin that
disagrees on one row must be reported.
"""
from __future__ import annotations

import importlib.util
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import check_skip  # noqa: E402

GATE = "workspace-fixture-road"
SEP = "\x1f"

# (lang, builder, road): the shapes every twin must agree on.
TABLE = [
    ("rust", "", "cargo"),
    ("c", "", "cmake"),
    ("cpp", "", "cmake"),
    ("mixed", "", "cmake"),
    ("c", "cargo", "cargo"),
    ("cpp", "cargo", "cargo"),
    ("rust", "cmake", "cmake"),
    ("mixed", "cmake", "cmake"),
]


# (lang, builder, build_subdir, target_dir, stamp dir): road x language.
STAMP_TABLE = [
    ("rust", "", "b", "t", "t"),
    ("rust", "", "b", "", "target"),
    ("rust", "cmake", "b", "t", "b"),
    ("c", "", "b", "t", "b"),
    ("c", "cargo", "b", "t", "t"),
    ("cpp", "cargo", "b", "", "target"),
    ("cpp", "", "b", "", "b"),
    ("mixed", "", "b", "t", "b"),
    ("mixed", "cmake", "b", "t", "b"),
]


def python_road():
    spec = importlib.util.spec_from_file_location(
        "workspace_fixture_units", ROOT / "scripts/build/workspace-fixture-units.py"
    )
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.row_road


def bash_roads(pairs: list[tuple[str, str]]) -> list[str]:
    """`nros_ws_row_road` over every pair, in ONE bash process."""
    script = (
        f'source "{ROOT}/scripts/lib/fixture-road.sh"\n'
        "while IFS=$'\\x1f' read -r lang builder; do nros_ws_row_road \"$lang\" \"$builder\"; done\n"
    )
    stdin = "".join(f"{lang}{SEP}{builder}\n" for lang, builder in pairs)
    out = subprocess.run(
        ["bash", "-c", script], input=stdin, capture_output=True, text=True, check=True
    ).stdout.splitlines()
    if len(out) != len(pairs):
        raise RuntimeError(f"bash answered {len(out)} of {len(pairs)} rows")
    return out


def disagreements(rows, bash, python) -> list[str]:
    """rows: (label, lang, builder, want-or-None). One line per disagreement."""
    got_bash = bash([(lang, b) for _, lang, b, _ in rows])
    found = []
    for (label, lang, builder, want), b in zip(rows, got_bash):
        p = python(lang, builder)
        if b != p or (want is not None and b != want):
            found.append(
                f"{label}: lang={lang!r} builder={builder!r} -> bash {b!r}, python {p!r}"
                + (f", want {want!r}" if want is not None else "")
            )
    return found


def bash_stamp_dirs(rows: list[tuple[str, str, str, str]]) -> list[str]:
    """`nros_ws_row_stamp_dir` over (lang, builder, build_subdir, target_dir), one bash process."""
    script = (
        f'source "{ROOT}/scripts/lib/fixture-road.sh"\n'
        "while IFS=$'\\x1f' read -r l b s t; do "
        'printf "%s\\n" "$(nros_ws_row_stamp_dir "$l" "$b" "$s" "$t")"; done\n'
    )
    stdin = "".join(SEP.join(r) + "\n" for r in rows)
    out = subprocess.run(
        ["bash", "-c", script], input=stdin, capture_output=True, text=True, check=True
    ).stdout.split("\n")[: len(rows)]
    if len(out) != len(rows):
        raise RuntimeError(f"bash answered {len(out)} of {len(rows)} stamp rows")
    return out


def stamp_problems(table, rows, roots, stamp, unresolved=None) -> list[str]:
    """table: (lang, builder, build_subdir, target_dir, want). rows: manifest
    records (fields split). roots: id -> artifact root. One line per problem.
    `unresolved`, if given, collects the ids of rows neither side can place here."""
    found = []
    got = stamp([t[:4] for t in table])
    for t, g in zip(table, got):
        if g != t[4]:
            found.append(f"table lang={t[0]!r} builder={t[1]!r}: stamp dir {g!r}, want {t[4]!r}")
    got = stamp([(f[1], f[14], f[5], f[6]) for f in rows])
    for f, g in zip(rows, got):
        root = roots.get(f[0])
        if root is None:
            continue
        where = f"{f[2].rstrip('/')}/{g}" if g else ""
        if root and (where == root or where.startswith(root + "/")):
            continue
        # Issue 2837: a scaffold row's cmake build dir is asked of the CLI only
        # once the project exists, so before that it names no stamp dir.
        if not g and f[0].startswith("scaffold-"):
            continue
        # A generated cmake image's build dir is asked of the CLI. Where the CLI
        # cannot be asked (a submodule-free clone), the manifest names neither a
        # build dir nor a root (`BUILD_DIR_UNKNOWN`), so there is nothing to
        # compare: NOT VERIFIED, never a mismatch and never OK.
        if not g and not root:
            if unresolved is not None:
                unresolved.append(f[0])
            continue
        found.append(f"row {f[0]} (lang {f[1]}, builder {f[14] or '-'}): stamp in "
                     f"{where or '(none)'}, artifact root {root or '(none)'}")
    return found


def manifest_records() -> list[list[str]]:
    out = subprocess.run(
        [sys.executable, str(ROOT / "scripts/build/fixtures-manifest.py"), "list-workspaces", "--for-probe"],
        capture_output=True, text=True, check=True,
    ).stdout
    return [rec.split(SEP) + [""] * 15 for rec in out.splitlines()]


def artifact_roots() -> dict[str, str]:
    out = subprocess.run(
        [sys.executable, str(ROOT / "scripts/build/fixtures-manifest.py"), "coords"],
        capture_output=True, text=True, check=True,
    ).stdout
    return {f[5]: f[6] for f in (l.split(SEP) for l in out.splitlines())
            if f[0] == "workspace_fixture" and len(f) > 6}


def manifest_rows():
    out = subprocess.run(
        [sys.executable, str(ROOT / "scripts/build/fixtures-manifest.py"), "list-workspaces"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    rows = []
    for rec in out.splitlines():
        f = rec.split(SEP) + [""] * 15
        rows.append((f"row {f[0]}", f[1], f[14], None))
    return rows


def self_test(python) -> int:
    table = [(f"table {lang}/{b or '-'}", lang, b, want) for lang, b, want in TABLE]
    found = disagreements(table, bash_roads, python)
    if found:
        print("check-workspace-fixture-road --self-test: the twins disagree on the fixed table:")
        for line in found:
            print(f"  {line}")
        return 1
    # Negative control: a bash twin that sends a builder-less Rust row to cmake
    # (the shape of the original defect's `set +u` reading) must be caught.
    def broken(pairs):
        return ["cmake" if (lang == "rust" and not b) else r for (lang, b), r in zip(pairs, bash_roads(pairs))]
    if not disagreements(table, broken, python):
        print("check-workspace-fixture-road --self-test: FAILED — a twin that disagrees was not reported")
        return 1
    found = stamp_problems(STAMP_TABLE, [], {}, bash_stamp_dirs)
    if found:
        print("check-workspace-fixture-road --self-test: the stamp dir disagrees with the table:")
        for line in found:
            print(f"  {line}")
        return 1
    # Negative control: issue 3163's reader, which chose the stamp dir by
    # language, must be caught on the table and on a Rust row on the cmake road.
    def by_lang(rows):
        return [(t or "target") if lang == "rust" else s for lang, _b, s, t in rows]
    rust_on_cmake = ["r1", "rust", "ws", "", "", "build-x", "", "", "", "", "", "", "", "", "cmake"]
    if not stamp_problems(STAMP_TABLE, [rust_on_cmake], {"r1": "ws/build-x"}, by_lang):
        print("check-workspace-fixture-road --self-test: FAILED — a language-keyed stamp dir was not reported")
        return 1
    # A row whose build dir the CLI could not name has no stamp dir and no root:
    # it is unresolved, not a mismatch. A row with a stamp dir and no root is
    # still a mismatch.
    unknown = ["u1", "c", "ws", "", "", "", "", "", "", "", "", "", "", "", ""]
    stray = ["u2", "c", "ws", "", "", "build-y", "", "", "", "", "", "", "", "", ""]
    pending: list[str] = []
    got = stamp_problems([], [unknown, stray], {"u1": "", "u2": ""}, bash_stamp_dirs, pending)
    if pending != ["u1"] or len(got) != 1 or "row u2 " not in got[0]:
        print("check-workspace-fixture-road --self-test: FAILED — an unresolvable row was "
              f"misreported (unresolved {pending}, problems {got})")
        return 1
    return 0


def main() -> int:
    python = python_road()
    if self_test(python):
        return 1
    table = [(f"table {lang}/{b or '-'}", lang, b, want) for lang, b, want in TABLE]
    rows = manifest_rows()
    if not rows:
        print("check-workspace-fixture-road: the manifest listed no workspace rows (wrong root, or the query failed)")
        return 1
    found = disagreements(table + rows, bash_roads, python)
    if found:
        print("check-workspace-fixture-road: the bash and Python roads disagree:\n")
        for line in found:
            print(f"  {line}")
        print(
            "\nOne decision, two spellings (issue 2463): `nros_ws_row_road` in "
            "scripts/lib/fixture-road.sh and `row_road` in "
            "scripts/build/workspace-fixture-units.py must answer alike."
        )
        return 1
    # One spelling: the writer and the reader of the stamp both call the helper.
    users = ["scripts/build/workspace-fixtures-build.sh", "scripts/test/workspace-fixture-stale.sh"]
    missing = [u for u in users if "nros_ws_row_stamp_dir" not in (ROOT / u).read_text()]
    if missing:
        print("check-workspace-fixture-road: these choose a stamp dir without "
              "`nros_ws_row_stamp_dir` (issue 3163): " + ", ".join(missing))
        return 1
    records = manifest_records()
    unresolved: list[str] = []
    found = stamp_problems(STAMP_TABLE, records, artifact_roots(), bash_stamp_dirs, unresolved)
    if found:
        print("check-workspace-fixture-road: a row's stamp dir is not its artifact root:\n")
        for line in found:
            print(f"  {line}")
        print(
            "\nIssue 3163: the fixture build and the staleness check find the stamp "
            "through `nros_ws_row_stamp_dir` (scripts/lib/fixture-road.sh), by ROAD, "
            "and it must land in the root `row_artifact_root` names."
        )
        return 1
    if unresolved:
        return check_skip.unverified(
            GATE,
            f"{len(unresolved)} row(s) have no build dir here (the CLI could not be "
            f"asked), so their stamp dir cannot be checked: {', '.join(unresolved[:5])}"
            + (" ..." if len(unresolved) > 5 else ""),
        )
    print(
        f"check-workspace-fixture-road: OK ({len(rows)} manifest row(s) and "
        f"{len(TABLE)} table case(s), bash and Python agree; {len(records)} stamp "
        f"dir(s) and {len(STAMP_TABLE)} road x language case(s) match the artifact roots)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
