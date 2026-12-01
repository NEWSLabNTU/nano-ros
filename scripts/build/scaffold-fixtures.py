#!/usr/bin/env python3
"""Write the stock-template scaffold fixture rows' projects (issue 2837).

Each `scaffold` row of `examples/fixtures.toml`'s derived rows (see
`scaffold_rows` in fixtures-manifest.py, which reads the set from
`scripts/lib/template_scaffolds.py`) is a project `nros new` writes:

    nros new <name> --template <role> --lang <lang> --rmw <rmw> --board <board>

into the row's ignored `dir` (`build/scaffolds/<name>`). The fixture builder
then builds it with `nros build`, like every other workspace row. This step
runs BEFORE the builder lists its rows, so a C/C++ row's build dir can be
asked of the CLI.

The project is regenerated every time, into a sibling temp dir, and only the
files whose content moved are copied in: an unchanged template leaves every
mtime alone (so the row stays fresh), and a template edit reaches the row's
sources (so it re-stales and rebuilds). A file the new scaffold no longer
writes is removed; the build's own output (`build/`) is never touched.

    scaffold-fixtures.py --platform <lane> [--id <row>] [--coords-from FILE]
"""
from __future__ import annotations

import argparse
import filecmp
import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MANIFEST = REPO / "examples" / "fixtures.toml"
# What `nros new` writes is the project; what a build writes is not.
BUILD_OUTPUT = {"build", "install", "log", "target"}
RECORD = ".nros-scaffold-files"


def _manifest():
    spec = importlib.util.spec_from_file_location(
        "fixtures_manifest", REPO / "scripts" / "build" / "fixtures-manifest.py"
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def rows(platform: str, row_id: str | None, coords_from: str | None) -> list[dict]:
    fm = _manifest()
    out = [r for r in fm.load_workspace_fixtures(str(MANIFEST)) if r.get("scaffold")]
    out = [r for r in out if r.get("platform") == platform]
    if row_id:
        out = [r for r in out if r.get("id") == row_id]
    if coords_from:
        coords = fm._coords_for(coords_from)
        out = [r for r in out if fm.row_in_coords(r, coords)]
    return out


def project_files(d: Path) -> set[str]:
    found = set()
    # walk-ok: a scaffold `nros new` just wrote into a temp dir, never tracked files
    for top, dirs, files in os.walk(d):
        rel_top = Path(top).relative_to(d)
        if rel_top == Path("."):
            dirs[:] = [x for x in dirs if x not in BUILD_OUTPUT]
        for f in files:
            rel = (rel_top / f).as_posix()
            if rel != RECORD:
                found.add(rel)
    return found


def scaffold(row: dict, nros: str) -> bool:
    s = row["scaffold"]
    dest = REPO / row["dir"]
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent, prefix=".scaffold-") as tmp:
        cmd = [
            nros, "new", s["name"],
            "--template", s["template"],
            "--lang", s["lang"],
            "--rmw", s["rmw"],
            "--board", s["board"],
        ]
        r = subprocess.run(cmd, cwd=tmp, capture_output=True, text=True)
        if r.returncode != 0:
            sys.stderr.write(
                f"  !! {row['id']}: `{' '.join(cmd)}` failed (rc={r.returncode}):\n"
                f"{r.stdout}{r.stderr}"
            )
            return False
        fresh = Path(tmp) / s["name"]
        new = project_files(fresh)
        old = set()
        if (dest / RECORD).is_file():
            old = set((dest / RECORD).read_text().split())
        changed = 0
        for rel in sorted(new):
            src, dst = fresh / rel, dest / rel
            if dst.is_file() and filecmp.cmp(src, dst, shallow=False):
                continue
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            changed += 1
        for rel in sorted(old - new):
            (dest / rel).unlink(missing_ok=True)
            changed += 1
        (dest / RECORD).write_text("\n".join(sorted(new)) + "\n")
    print(f"  scaffold {row['id']}: {changed} file(s) changed")
    return True


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--platform", required=True)
    ap.add_argument("--id")
    ap.add_argument("--coords-from")
    ap.add_argument("--nros", default=os.environ.get("NROS_CLI", "nros"))
    a = ap.parse_args()
    want = rows(a.platform, a.id, a.coords_from)
    failed = [r["id"] for r in want if not scaffold(r, a.nros)]
    if failed:
        sys.stderr.write(f"scaffold-fixtures: {len(failed)} scaffold(s) failed: {', '.join(failed)}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
