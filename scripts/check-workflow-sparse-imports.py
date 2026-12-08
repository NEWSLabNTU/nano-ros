#!/usr/bin/env python3
"""A sparse-checkout job holds every in-repo Python module its scripts import.

A job that checks out `sparse-checkout: <paths>` and then runs
`python3 scripts/.../x.py` fails at import if x.py (or anything it imports
from the repo) lives outside those paths. Nothing notices before the run:
the script passes every local gate, because a local checkout is whole.
issues-mirror.yml (sparse `scripts/issues`) and automation.yml's
board-status (sparse `scripts/ci`) both went red that way once their
scripts started importing `scripts/lib/board_gql.py`.

For every job with a sparse checkout, this reads each `scripts/**.py` its
`run:` steps name, follows the in-repo imports (the script's own dir,
`scripts/lib`, and `../lib` beside it: the `sys.path` inserts these scripts
use), and fails on any file outside the sparse paths.

Runs its self-test on every run, before the scan.
"""
from __future__ import annotations

import ast
import os
import re
import sys
import tempfile
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parent.parent
SCRIPT_RE = re.compile(r"(scripts/[\w./-]+\.py)")


def sparse_paths(value) -> list[str]:
    text = value if isinstance(value, str) else "\n".join(value)
    return [p.strip().strip("/") for p in text.splitlines() if p.strip()]


def covered(path: str, sparse: list[str]) -> bool:
    return any(path == p or path.startswith(p + "/") for p in sparse)


def local_imports(root: Path, rel: str) -> set[str]:
    try:
        tree = ast.parse((root / rel).read_text())
    except (OSError, SyntaxError, UnicodeDecodeError):
        return set()
    here = os.path.dirname(rel)
    bases = {here, "scripts/lib", os.path.join(os.path.dirname(here), "lib")}
    out = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            names = [a.name for a in node.names]
        elif isinstance(node, ast.ImportFrom) and node.module and node.level == 0:
            names = [node.module]
        else:
            continue
        for name in names:
            top = name.split(".")[0]
            for base in bases:
                cand = os.path.normpath(os.path.join(base, top + ".py"))
                if (root / cand).is_file():
                    out.add(cand)
    return out


def problems(root: Path) -> list[str]:
    out = []
    for wf in sorted((root / ".github/workflows").glob("*.y*ml")):
        doc = yaml.safe_load(wf.read_text()) or {}
        for job_name, job in (doc.get("jobs") or {}).items():
            sparse, runs = None, []
            for step in job.get("steps") or []:
                with_ = step.get("with") or {}
                if "actions/checkout" in str(step.get("uses", "")) and "sparse-checkout" in with_:
                    sparse = sparse_paths(with_["sparse-checkout"])
                runs.append(str(step.get("run", "")))
            if not sparse:
                continue
            todo = [s for s in SCRIPT_RE.findall("\n".join(runs)) if (root / s).is_file()]
            seen: set[str] = set()
            while todo:
                f = todo.pop()
                if f not in seen:
                    seen.add(f)
                    todo.extend(local_imports(root, f))
            for f in sorted(seen):
                if not covered(f, sparse):
                    out.append(f"{wf.relative_to(root)} job `{job_name}`: runs or imports {f}, "
                               f"outside its sparse checkout {sparse}")
    return out


def self_test() -> None:
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        (root / ".github/workflows").mkdir(parents=True)
        (root / "scripts/a").mkdir(parents=True)
        (root / "scripts/lib").mkdir(parents=True)
        (root / "scripts/lib/helper.py").write_text("X = 1\n")
        (root / "scripts/a/run.py").write_text("import json\nfrom helper import X\n")
        job = ("jobs:\n  j:\n    runs-on: ubuntu-latest\n    steps:\n"
               "      - uses: actions/checkout@v4\n        with:\n          sparse-checkout: {sp}\n"
               "      - run: python3 scripts/a/run.py\n")
        wf = root / ".github/workflows/w.yml"
        checks = []
        wf.write_text(job.format(sp="scripts/a"))
        checks.append(("an import outside the sparse paths is reported",
                       any("scripts/lib/helper.py" in p for p in problems(root))))
        wf.write_text(job.format(sp="|\n            scripts/a\n            scripts/lib/helper.py"))
        checks.append(("a listed import is clean", problems(root) == []))
        wf.write_text(job.format(sp="scripts"))
        checks.append(("a parent dir covers it", problems(root) == []))
        wf.write_text(job.replace("        with:\n          sparse-checkout: {sp}\n", ""))
        checks.append(("a whole checkout is not checked", problems(root) == []))
    bad = [name for name, ok in checks if not ok]
    if bad:
        sys.exit("check-workflow-sparse-imports: SELF-TEST FAILED: " + "; ".join(bad))


def main() -> int:
    self_test()
    found = problems(REPO)
    if found:
        print("check-workflow-sparse-imports: FAIL")
        for p in found:
            print("  " + p)
        print("  Add the file (or its dir) to the job's `sparse-checkout:` list.")
        return 1
    print("check-workflow-sparse-imports: OK (every sparse-checkout job holds what its scripts import)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
