#!/usr/bin/env python3
"""A generated cmake image's fixture build dir is the CLI's answer, never a
literal, and without the CLI it is UNKNOWN, never a guess.

`examples/fixtures.toml` names no `build_subdir` for a `[[workspace_fixture]]`
row whose image builds on the cmake road: `fixtures-manifest.py`
(`derive_cmake_build_dirs`) asks `nros dev image facts --all --json`, the planner's
own `cmake_build_dir_for`, through `scripts/lib/cmake_build_dirs.py`. The
fixture build and the test resolver both read that one value.

This gate checks:
  * no such row carries a hand-written `build_subdir` (the loader refuses one);
  * with a fresh in-tree CLI, every such row has a derived build dir;
  * a self-test, on every run, with negative controls:
      - no CLI: every such row is UNKNOWN, its artifact root is empty, the lane
        filter never omits it (a lane whose coordinates exclude it still
        builds it), and it is still listed by `coords`, so the run never skips
        it either;
      - a planted hand-written `build_subdir` is refused;
      - a CLI answer that is not a cmake build dir is refused.

No in-tree CLI, or a stale one, makes the second check NOT VERIFIED; the
self-test needs no CLI.
"""

from __future__ import annotations

import importlib.util
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
sys.path.insert(0, str(ROOT / "scripts" / "build"))
MANIFEST = ROOT / "examples" / "fixtures.toml"
NAME = "fixture-cmake-build-dirs"


def manifest_module():
    """A FRESH copy of fixtures-manifest.py, so no case sees another's cache."""
    spec = importlib.util.spec_from_file_location(
        "_fm_build_dirs", ROOT / "scripts/build/fixtures-manifest.py"
    )
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def with_facts(fake):
    """Load the real manifest with `cmake_build_dirs.dirs` replaced by `fake`."""
    import cmake_build_dirs

    real = cmake_build_dirs.dirs
    cmake_build_dirs.dirs = fake
    try:
        fm = manifest_module()
        return fm, fm.load_workspace_fixtures(str(MANIFEST))
    finally:
        cmake_build_dirs.dirs = real


def refused(manifest_text: str, fake) -> bool:
    import cmake_build_dirs

    real = cmake_build_dirs.dirs
    cmake_build_dirs.dirs = fake
    try:
        with tempfile.TemporaryDirectory() as t:
            # Authored rows only: the derived board-example rows resolve
            # against the manifest's checkout, which `<t>` is not.
            p = Path(t) / "examples" / "fixtures.toml"
            p.parent.mkdir()
            p.write_text(manifest_text.replace("\n[board_example_lanes]\n", "\n[board_example_lanes_off]\n"))
            try:
                manifest_module().load_workspace_fixtures(str(p))
            except SystemExit:
                return True
            return False
    finally:
        cmake_build_dirs.dirs = real


def self_test() -> list[str]:
    errors = []

    # No CLI: unknown, unattributable, never omitted, never dropped.
    fm, rows = with_facts(lambda ws, **_: (None, "self-test: no CLI"))
    wanted = [e for e in rows if fm.wants_derived_build_dir(e)]
    if not wanted:
        errors.append("self-test: no generated cmake image row found; the check is vacuous")
    with tempfile.NamedTemporaryFile("w", suffix=".coords", delete=False) as c:
        c.write("no-such-platform,rust,zenoh\n")
        empty_lane = c.name

    class A:
        """Filter args: only `--coords-from`, every other filter unset."""

        coords_from = empty_lane

        def __getattr__(self, _name):
            return None

    A = A()

    for e in wanted:
        rid = e.get("id")
        if e.get("scaffold"):
            # Issue 2837 -- a stock-template scaffold row owns its dir: with no
            # CLI (or no project yet) that dir is its root, and it is skippable
            # like every workspace row, attributed by id. Held to THAT rule.
            if fm.row_artifact_root(e) != e["dir"].rstrip("/"):
                errors.append(f"self-test: scaffold row {rid}'s root is not its own dir")
            if not fm.row_is_lane_skippable(e, rows, kind="workspace_fixture"):
                errors.append(f"self-test: a lane may never omit scaffold row {rid}")
            continue
        if not e.get(fm.BUILD_DIR_UNKNOWN) or "build_subdir" in e:
            errors.append(f"self-test: no CLI, but {rid} has a build dir {e.get('build_subdir')!r}")
        if fm.row_artifact_root(e) != "":
            errors.append(f"self-test: no CLI, but {rid} has an artifact root")
        if fm.row_is_lane_skippable(e, rows, kind="workspace_fixture"):
            errors.append(f"self-test: no CLI, but a lane may omit {rid}")
        if not fm.matches_filters(e, A, all_entries=rows, kind="workspace_fixture"):
            errors.append(f"self-test: no CLI, and a lane excluding {rid}'s coordinate omits it")
    Path(empty_lane).unlink()

    text = MANIFEST.read_text()
    one = next(e for e in wanted)
    planted = text.replace(f'id = "{one["id"]}"\n', f'id = "{one["id"]}"\nbuild_subdir = "build/x/cmake"\n', 1)
    if planted == text:
        errors.append(f"self-test: could not plant a build_subdir on {one['id']}")
    elif not refused(planted, lambda ws, **_: (None, "self-test")):
        errors.append("self-test: a hand-written build_subdir on a generated cmake row was accepted")

    def wrong(ws, **_):
        return {w: {} for w in ws}, None

    if not refused(text, wrong):
        errors.append("self-test: a CLI answer naming no cmake build dir was accepted")
    return errors


def main() -> int:
    errors = self_test()
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    import cmake_build_dirs

    fm = manifest_module()
    rows = fm.load_workspace_fixtures(str(MANIFEST))
    wanted = [e for e in rows if fm.wants_derived_build_dir(e)]
    # Issue 2837 -- a stock-template scaffold row's project is written at
    # build time, so before then its build dir cannot be asked of any CLI. It
    # is counted, never a reason to call the rest unverified.
    pending = [e for e in wanted if e.get(fm.SCAFFOLD_PENDING)]
    wanted = [e for e in wanted if not e.get(fm.SCAFFOLD_PENDING)]
    unknown = [e for e in wanted if e.get(fm.BUILD_DIR_UNKNOWN)]
    if unknown:
        import check_skip

        return check_skip.unverified(NAME, unknown[0][fm.BUILD_DIR_UNKNOWN])
    missing = [e["id"] for e in wanted if not e.get("build_subdir")]
    if missing:
        print(f"{NAME}: no derived build dir for: {', '.join(missing)}", file=sys.stderr)
        return 1
    note = f"; {len(pending)} scaffold row(s) not yet scaffolded, asked when built" if pending else ""
    print(f"{NAME}: OK ({len(wanted)} generated cmake image row(s), each build dir from the CLI{note}; self-test passed)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
