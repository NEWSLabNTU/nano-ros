#!/usr/bin/env python3
"""#5779 -- the CMake-road smoke of `just ci matrix build`.

`just ci matrix build` is tier 2's build-and-link depth, and the docs send a
change under `cmake/` there. Until #5779 it ran only `l3`, the cargo road, so
it configured no CMake image and a green said nothing about a toolchain file.
This adds one cheap C or C++ image per cross toolchain file.

The set of toolchain files is DERIVED (every `cmake/toolchain/*.cmake`);
`.config/cmake-toolchain-smoke.toml` says how each one is smoked.

    cmake-toolchain-smoke.py --check      # the table covers the derived set
    cmake-toolchain-smoke.py --plan       # one shell command per smoke
    cmake-toolchain-smoke.py --self-test

`--check` holds both directions (a toolchain file with no entry, an entry for
no file), that every entry is exactly one kind, that a `row` is a
`[[workspace_fixture]]` and a `checks` name a recipe, and, where a row's board
states a `toolchain_file`, that it is the file the row is credited with.
"""
from __future__ import annotations

import argparse
import re
import shlex
import sys
import tempfile

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10 hosts
    import tomli as tomllib  # type: ignore[no-redef]
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import fixture_rows  # noqa: E402  (the one reader of fixtures.toml's rows)
import system_toml  # noqa: E402  (the one reader of a system.toml)
TABLE = Path(".config/cmake-toolchain-smoke.toml")
TOOLCHAIN_DIR = Path("cmake/toolchain")
KINDS = ("row", "checks", "none")


def toolchain_files(root: Path) -> list[str]:
    return sorted(p.name for p in (root / TOOLCHAIN_DIR).glob("*.cmake"))


def workspace_rows(root: Path) -> dict[str, dict]:
    data = fixture_rows.load_manifest(root / "examples/fixtures.toml")
    return {r["id"]: r for r in data.get("workspace_fixture", []) if "id" in r}


def check_recipes(root: Path) -> set[str]:
    names: set[str] = set()
    for f in (root / "just/check").glob("*.just"):
        for line in f.read_text().splitlines():
            m = re.match(r"^([a-z0-9][a-z0-9-]*)\s*(?:[a-z_]+=\S*\s*)*:", line)
            if m:
                names.add(m.group(1))
    return names


def board_toolchain_files(root: Path) -> dict[str, str]:
    """Board name -> the `toolchain_file` its descriptor states, if any."""
    out: dict[str, str] = {}
    for f in (root / "packages/boards").glob("*/nros-board.toml"):
        try:
            data = tomllib.loads(f.read_text())
        except tomllib.TOMLDecodeError:
            continue
        boards = data.get("board", [])
        if isinstance(boards, dict):
            boards = [boards]
        # Per [[board]]: one descriptor may hold several boards, and its
        # `[board.cmake]` belongs to the [[board]] above it.
        for b in boards:
            stated = _find_key(b, "toolchain_file")
            if not stated:
                continue
            for name in b.get("names", []):
                out[name] = Path(stated).name
    return out


def _find_key(node, key):
    if isinstance(node, dict):
        if isinstance(node.get(key), str):
            return node[key]
        for v in node.values():
            found = _find_key(v, key)
            if found:
                return found
    elif isinstance(node, list):
        for v in node:
            found = _find_key(v, key)
            if found:
                return found
    return None


def row_board(root: Path, row: dict) -> str | None:
    system = root / row["dir"] / row.get("bringup", "") / "system.toml"
    if not system.is_file() or not row.get("image"):
        return None
    data = system_toml.load(system)
    return data.get("image", {}).get(row["image"], {}).get("board")


def check(root: Path) -> list[str]:
    table = tomllib.loads((root / TABLE).read_text())
    files = toolchain_files(root)
    rows = workspace_rows(root)
    recipes = check_recipes(root)
    boards = board_toolchain_files(root)
    errs: list[str] = []
    for f in files:
        if f not in table:
            errs.append(
                f"cmake/toolchain/{f} has no entry in {TABLE}: give it a `row` (a "
                "workspace fixture that builds through it), `checks`, or `none` with "
                "the reason it needs no smoke"
            )
    for name, entry in sorted(table.items()):
        if name not in files:
            errs.append(f"{TABLE}: [\"{name}\"] names no file under cmake/toolchain/")
            continue
        kinds = [k for k in KINDS if k in entry]
        if len(kinds) != 1:
            errs.append(f"{TABLE}: [\"{name}\"] must set exactly one of {KINDS}, sets {kinds}")
            continue
        kind = kinds[0]
        if kind == "row":
            rid = entry["row"]
            if rid not in rows:
                errs.append(f"{TABLE}: [\"{name}\"] row `{rid}` is no [[workspace_fixture]] id")
                continue
            board = row_board(root, rows[rid])
            stated = boards.get(board or "")
            if stated and stated != name:
                errs.append(
                    f"{TABLE}: [\"{name}\"] row `{rid}` builds for board `{board}`, whose "
                    f"descriptor names toolchain_file {stated}, not {name}"
                )
        elif kind == "checks":
            if not entry["checks"]:
                errs.append(f"{TABLE}: [\"{name}\"] checks is empty")
            for c in entry["checks"]:
                if c not in recipes:
                    errs.append(f"{TABLE}: [\"{name}\"] `just check {c}` is no recipe")
        elif not str(entry["none"]).strip():
            errs.append(f"{TABLE}: [\"{name}\"] `none` needs its reason")
    return errs


def plan(root: Path) -> list[str]:
    table = tomllib.loads((root / TABLE).read_text())
    rows = workspace_rows(root)
    cmds: list[str] = []
    seen: set[str] = set()
    for name in toolchain_files(root):
        entry = table.get(name, {})
        if "row" in entry:
            r = rows[entry["row"]]
            cmds.append(
                "bash scripts/build/workspace-fixtures-build.sh "
                f"{shlex.quote(r['platform'])} --id {shlex.quote(r['id'])}"
            )
        for c in entry.get("checks", []):
            if c not in seen:
                seen.add(c)
                cmds.append(f"just check {shlex.quote(c)}")
    return cmds


def self_test() -> int:
    fails = 0

    def case(label: str, want_substr: str | None, files: dict[str, str]) -> None:
        nonlocal fails
        with tempfile.TemporaryDirectory() as d:
            r = Path(d)
            base = {
                "cmake/toolchain/a.cmake": "",
                "cmake/toolchain/b.cmake": "",
                "examples/fixtures.toml": (
                    '[[workspace_fixture]]\nid = "ra"\nplatform = "p"\ndir = "ws"\n'
                    'bringup = "src/br"\nimage = "img"\n'
                ),
                "ws/src/br/system.toml": '[image.img]\nboard = "bd"\n',
                "packages/boards/bd/nros-board.toml": (
                    '[[board]]\nnames = ["bd"]\n[board.cmake]\n'
                    'toolchain_file = "cmake/toolchain/a.cmake"\n'
                ),
                "just/check/x.just": "some-check:\n    true\n",
                str(TABLE): (
                    '["a.cmake"]\nrow = "ra"\n["b.cmake"]\nchecks = ["some-check"]\n'
                ),
            }
            base.update(files)
            for p, text in base.items():
                if text is None:
                    continue
                (r / p).parent.mkdir(parents=True, exist_ok=True)
                (r / p).write_text(text)
            errs = check(r)
            ok = (not errs) if want_substr is None else any(want_substr in e for e in errs)
            print(f"  {'ok  ' if ok else 'FAIL'} {label}")
            if not ok:
                print("       errors:", errs)
                fails += 1

    case("the table covers the derived set", None, {})
    case("a new toolchain file with no entry fails", "c.cmake has no entry",
         {"cmake/toolchain/c.cmake": ""})
    case("an entry for no file fails", "names no file",
         {str(TABLE): '["a.cmake"]\nrow = "ra"\n["b.cmake"]\nnone = "x"\n["gone.cmake"]\nnone = "y"\n'})
    case("two kinds in one entry fail", "exactly one of",
         {str(TABLE): '["a.cmake"]\nrow = "ra"\nnone = "x"\n["b.cmake"]\nnone = "y"\n'})
    case("a row that is no workspace fixture fails", "is no [[workspace_fixture]]",
         {str(TABLE): '["a.cmake"]\nrow = "nope"\n["b.cmake"]\nnone = "y"\n'})
    case("a row whose board names another toolchain file fails", "not b.cmake",
         {str(TABLE): '["a.cmake"]\nnone = "x"\n["b.cmake"]\nrow = "ra"\n'})
    case("each [[board]] of one descriptor keeps its own toolchain file", None,
         {"packages/boards/bd/nros-board.toml": (
             '[[board]]\nnames = ["other"]\n[board.cmake]\n'
             'toolchain_file = "cmake/toolchain/b.cmake"\n'
             '[[board]]\nnames = ["bd"]\n[board.cmake]\n'
             'toolchain_file = "cmake/toolchain/a.cmake"\n')})
    case("an unknown check recipe fails", "is no recipe",
         {str(TABLE): '["a.cmake"]\nrow = "ra"\n["b.cmake"]\nchecks = ["nope"]\n'})
    case("an empty reason fails", "needs its reason",
         {str(TABLE): '["a.cmake"]\nrow = "ra"\n["b.cmake"]\nnone = " "\n'})
    print(f"cmake-toolchain-smoke self-test: {'OK' if not fails else 'FAILED'}")
    return 1 if fails else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--check", action="store_true")
    g.add_argument("--plan", action="store_true")
    g.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if a.check:
        # The negative control runs on the normal path (check-gate-selftests).
        if self_test() != 0:
            return 1
        errs = check(ROOT)
        for e in errs:
            print(f"check-cmake-toolchain-smoke: {e}", file=sys.stderr)
        if errs:
            return 1
        print(f"check-cmake-toolchain-smoke: {len(toolchain_files(ROOT))} toolchain file(s), "
              "each smoked or exempt with a reason")
        return 0
    for c in plan(ROOT):
        print(c)
    return 0


if __name__ == "__main__":
    sys.exit(main())
