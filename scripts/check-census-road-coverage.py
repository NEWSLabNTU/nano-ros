#!/usr/bin/env python3
"""Every build road, in every language it builds, has an image whose sizing
descriptor is checked against what the image declares -- issue 3150, GL-0160.

# The failure this prevents

Each road that counted an image for itself drifted, and each time the build
succeeded: a model road stated one node for an image that registers three
(issue 1407), a standalone leaf failed on a budget it never received (issue
1378), and on 2026-12-05 one road stopped passing the descriptor to the census
host build, so a parameter store fell back to its 32-slot default (PR #5569).
A runtime test or a downstream CI run found each one.

The runtime half (`packages/testing/nros-tests/tests/census_road_coverage.rs`)
reads each covering image's built descriptor and compares it with the image's
own plan or census. This is the STATIC half: that the set of covering images
is total over the roads, so a new road, or a new language on a road, fails
here instead of being missed.

# What it checks

The (road, language) pairs are DERIVED, never listed here: the roads are the
keys of `ROADS` in `scripts/nros-build-wiring.py` (read through its `--json`,
and tied to the `Driver` enum by `check-build-wiring-roads`), and the
languages are each road's `languages` there. Against
`config/census-road-coverage.toml`, both directions:

* every derived pair has an `[[image]]` or a `[[refusal]]` (one refusal, and
  never both);
* every entry names a derived pair, and a refusal names an issue whose file is
  OPEN under `docs/issues/` (an archived issue means the refusal is stale);
* every `[[image]]` names a row that exists in `examples/fixtures.toml`, whose
  `lang` is the pair's (a `mixed` row answers for any language) and whose road
  is the pair's.

A row's road is `driver_for`'s rule (plan.rs): a Zephyr platform is `West`, a
pure-Rust row is `Cargo`, anything else `CMake`. That is a mirror of the Rust
function, so this gate also asserts the function still has those three arms; a
change to the rule fails here until the mirror moves with it.

Run: `just check census-road-coverage`  (also `--self-test`)
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

try:
    import tomllib  # Python 3.11+
except ModuleNotFoundError:  # pragma: no cover - 3.10 hosts (the ros2 box)
    import tomli as tomllib

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts/lib"))
import fixture_rows as manifest_rows  # noqa: E402  the manifest with its derived rows
TABLE = ROOT / "config/census-road-coverage.toml"
WIRING = ROOT / "scripts/nros-build-wiring.py"
FIXTURES = ROOT / "examples/fixtures.toml"
PLAN = ROOT / "packages/cli/nros-cli-core/src/builder/plan.rs"
ISSUES = ROOT / "docs/issues"

PRODUCERS = {"leaf", "model", "declaration", "census-host"}

# The arms of `driver_for` the row-road mirror below depends on. Matched on
# the source with whitespace collapsed, so formatting does not move them.
DRIVER_ARMS = (
    '"zephyr" => Ok(Driver::West)',
    "_ if has_non_rust => Ok(Driver::CMake)",
    "_ => Ok(Driver::Cargo)",
)


def derived_pairs(roads: dict) -> set[tuple[str, str]]:
    """(road, lang) for every road in the wiring map and each language it builds."""
    return {(road, lang) for road, r in roads.items() for lang in r.get("languages", [])}


def row_road(row: dict) -> str:
    """The road `driver_for` picks for a fixture row: see the module doc."""
    platform = str(row.get("platform", ""))
    if platform.startswith("zephyr") or row.get("builder") == "west":
        return "West"
    return "Cargo" if row.get("lang") == "rust" else "CMake"


def problems(roads: dict, table: dict, rows: dict[str, dict], open_issues: set[int],
             archived_issues: set[int]) -> list[str]:
    out: list[str] = []
    pairs = derived_pairs(roads)
    for road, r in roads.items():
        if not r.get("languages"):
            out.append(f"road `{road}` states no `languages` in scripts/nros-build-wiring.py, "
                       "so no pair of it can be covered")

    images = table.get("image", [])
    refusals = table.get("refusal", [])
    covered: dict[tuple[str, str], list[str]] = {}
    refused: dict[tuple[str, str], list[dict]] = {}

    for i, e in enumerate(images):
        pair = (e.get("road"), e.get("lang"))
        where = f"[[image]] #{i + 1} ({e.get('row')})"
        if pair not in pairs:
            out.append(f"{where}: ({pair[0]}, {pair[1]}) is not a road and language the wiring "
                       f"map derives ({', '.join(f'{a}/{b}' for a, b in sorted(pairs))})")
        if e.get("producer") not in PRODUCERS:
            out.append(f"{where}: producer `{e.get('producer')}` is not one of "
                       f"{', '.join(sorted(PRODUCERS))}")
        row = rows.get(e.get("row"))
        if row is None:
            out.append(f"{where}: no row with id `{e.get('row')}` in examples/fixtures.toml")
        else:
            if row.get("lang") not in (pair[1], "mixed"):
                out.append(f"{where}: the row builds `{row.get('lang')}`, not `{pair[1]}`")
            if row_road(row) != pair[0]:
                out.append(f"{where}: the row is built by the {row_road(row)} road, "
                           f"not {pair[0]}")
        covered.setdefault(pair, []).append(str(e.get("row")))

    for i, e in enumerate(refusals):
        pair = (e.get("road"), e.get("lang"))
        where = f"[[refusal]] #{i + 1} ({pair[0]}/{pair[1]})"
        if pair not in pairs:
            out.append(f"{where}: not a road and language the wiring map derives")
        issue = e.get("issue")
        if not isinstance(issue, int):
            out.append(f"{where}: names no issue (`issue = <number>`); a refusal without one "
                       "is a gap nobody owns")
        elif issue in archived_issues and issue not in open_issues:
            out.append(f"{where}: issue {issue:04d} is archived, so the refusal is stale; "
                       "cover the pair with an image")
        elif issue not in open_issues:
            out.append(f"{where}: issue {issue:04d} has no file under docs/issues/")
        if not str(e.get("reason", "")).strip():
            out.append(f"{where}: states no reason")
        refused.setdefault(pair, []).append(e)

    for pair in sorted(pairs):
        if pair in covered and pair in refused:
            out.append(f"({pair[0]}, {pair[1]}) has both an image ({', '.join(covered[pair])}) "
                       "and a refusal; drop the refusal")
        elif len(refused.get(pair, [])) > 1:
            out.append(f"({pair[0]}, {pair[1]}) is refused more than once; keep one")
        elif pair not in covered and pair not in refused:
            out.append(f"({pair[0]}, {pair[1]}): the {pair[0]} road builds {pair[1]}, and no "
                       "image in config/census-road-coverage.toml checks its sizing "
                       "descriptor. Add an `[[image]]` naming a fixture row that builds it, "
                       "or a `[[refusal]]` naming the issue that says why none can")
    return out


def issue_numbers(d: Path) -> set[int]:
    if not d.is_dir():
        return set()
    return {int(m.group(1)) for p in d.glob("*.md") if (m := re.match(r"(\d{4})-", p.name))}


def fixture_rows(manifest: dict) -> dict[str, dict]:
    rows: dict[str, dict] = {}
    for table in ("workspace_fixture", "fixture"):
        for r in manifest.get(table, []):
            if isinstance(r, dict) and r.get("id"):
                rows[r["id"]] = r
    return rows


def driver_arms_hold(plan_src: str) -> list[str]:
    flat = re.sub(r"\s+", " ", plan_src)
    return [a for a in DRIVER_ARMS if re.sub(r"\s+", " ", a) not in flat]


def self_test() -> int:
    bad = 0

    def chk(label: str, ok: bool) -> None:
        nonlocal bad
        print(f"  {'ok' if ok else 'FAIL'}  {label}")
        if not ok:
            bad = 1

    roads = {"Cargo": {"languages": ["rust"]}, "CMake": {"languages": ["c", "cpp"]}}
    rows = {
        "r": {"platform": "linux", "lang": "rust"},
        "c": {"platform": "nuttx", "lang": "c"},
        "p": {"platform": "linux", "lang": "cpp"},
        "z": {"platform": "zephyr", "lang": "c"},
    }
    ok_table = {"image": [
        {"road": "Cargo", "lang": "rust", "row": "r", "producer": "leaf"},
        {"road": "CMake", "lang": "c", "row": "c", "producer": "model"},
        {"road": "CMake", "lang": "cpp", "row": "p", "producer": "model"},
    ]}
    chk("a total table passes", problems(roads, ok_table, rows, {7}, set()) == [])

    # Every negative control asserts on the computed findings, so a tree that
    # happens to be clean cannot make one pass for the wrong reason.
    dropped = {"image": ok_table["image"][:2]}
    got = problems(roads, dropped, rows, set(), set())
    chk("a pair with no image is named", any("(CMake, cpp)" in p for p in got))

    new_road = {**roads, "Make": {"languages": ["c"]}}
    got = problems(new_road, ok_table, rows, set(), set())
    chk("a new road in the wiring map fails until it is covered",
        any("(Make, c)" in p for p in got))

    got = problems({**roads, "West": {}}, ok_table, rows, set(), set())
    chk("a road with no languages is a finding", any("`West` states no" in p for p in got))

    extra = {"image": ok_table["image"] + [
        {"road": "Cargo", "lang": "c", "row": "c", "producer": "model"}]}
    chk("an entry naming a pair the map does not derive is a finding",
        any("(Cargo, c) is not" in p for p in problems(roads, extra, rows, set(), set())))

    wrong = {"image": ok_table["image"][:2] + [
        {"road": "CMake", "lang": "cpp", "row": "nope", "producer": "model"}]}
    chk("an unknown row is a finding",
        any("no row with id `nope`" in p for p in problems(roads, wrong, rows, set(), set())))

    lang = {"image": ok_table["image"][:2] + [
        {"road": "CMake", "lang": "cpp", "row": "c", "producer": "model"}]}
    chk("a row of another language is a finding",
        any("builds `c`, not `cpp`" in p for p in problems(roads, lang, rows, set(), set())))

    road = {"image": ok_table["image"][:1] + ok_table["image"][2:] + [
        {"road": "CMake", "lang": "c", "row": "z", "producer": "model"}]}
    chk("a row on another road is a finding",
        any("West road, not CMake" in p for p in problems(roads, road, rows, set(), set())))

    ref = {"image": ok_table["image"][:2], "refusal": [
        {"road": "CMake", "lang": "cpp", "issue": 7, "reason": "no image yet"}]}
    chk("a refusal naming an open issue covers its pair",
        problems(roads, ref, rows, {7}, set()) == [])
    chk("a refusal naming no issue is a finding",
        any("names no issue" in p for p in problems(
            roads, {"image": ref["image"], "refusal": [{"road": "CMake", "lang": "cpp",
                                                        "reason": "x"}]}, rows, set(), set())))
    chk("a refusal naming an archived issue is stale",
        any("archived" in p for p in problems(roads, ref, rows, set(), {7})))
    both = {"image": ok_table["image"], "refusal": ref["refusal"]}
    chk("a pair with an image AND a refusal is a finding",
        any("drop the refusal" in p for p in problems(roads, both, rows, {7}, set())))

    chk("the driver_for arms are read off the source",
        driver_arms_hold('match p {\n "zephyr" => Ok(Driver::West),\n'
                         ' _ if has_non_rust =>\n Ok(Driver::CMake),\n _ => Ok(Driver::Cargo),\n}')
        == [])
    chk("a changed driver_for arm is a finding",
        driver_arms_hold('"zephyr" => Ok(Driver::West), _ => Ok(Driver::Cargo)') != [])
    return bad


def main() -> int:
    if "--self-test" in sys.argv:
        return self_test()
    # The controls run on the NORMAL path too: a negative control nobody
    # invokes proves nothing about the run that matters.
    if self_test() != 0:
        print("[FAIL] the self-test did not pass, so nothing below is trustworthy.",
              file=sys.stderr)
        return 1

    out = subprocess.run([sys.executable, str(WIRING), "--json"], cwd=ROOT,
                         capture_output=True, text=True)
    if out.returncode != 0:
        print(f"[FAIL] {WIRING.relative_to(ROOT)} --json exited {out.returncode}:\n"
              f"{out.stderr}", file=sys.stderr)
        return 1
    roads = json.loads(out.stdout).get("roads") or {}
    if not roads:
        print("[FAIL] the wiring map lists no roads; with none this gate would check nothing",
              file=sys.stderr)
        return 1

    fail = 0
    missing_arms = driver_arms_hold(PLAN.read_text(encoding="utf-8"))
    for arm in missing_arms:
        print(f"[FAIL] `driver_for` in {PLAN.relative_to(ROOT)} no longer has the arm "
              f"`{arm}`, which this gate's row-road rule mirrors. Move `row_road` in "
              f"{Path(__file__).relative_to(ROOT)} with it.", file=sys.stderr)
        fail = 1

    table = tomllib.loads(TABLE.read_text(encoding="utf-8"))
    rows = fixture_rows(manifest_rows.load_manifest(FIXTURES))
    found = problems(roads, table, rows, issue_numbers(ISSUES),
                     issue_numbers(ISSUES / "archived"))
    for p in found:
        print(f"[FAIL] {p}", file=sys.stderr)
    if found or fail:
        return 1

    pairs = sorted(derived_pairs(roads))
    print(f"check-census-road-coverage: OK -- {len(pairs)} road/language pair(s) "
          f"({', '.join(f'{a}/{b}' for a, b in pairs)}), each covered by "
          f"{len(table.get('image', []))} image row(s) or refused with an open issue "
          f"({len(table.get('refusal', []))}).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
