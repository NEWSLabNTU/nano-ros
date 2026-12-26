#!/usr/bin/env python3
"""Flakes per week, counted from the quarantine's own history (phase-596 W7).

A flake here is a test that failed in a lane and passed solo, so it got a
`.config/flake-quarantine.toml` entry (D4: no retries; the solo re-run
classifies, and the entry is how it stops blocking). So the file's git history
IS the record: no second, hand-kept log that could disagree with it.

For every commit that touched the file, the entries (keyed by binary + test)
before and after are compared:

  added    an entry that appears: a new flake, counted in the ISO week of the
           commit that added it;
  removed  an entry that disappears: unquarantined (fixed, or its issue closed).

Usage:
  flake-count.py [--since YYYY-MM-DD]     a table per ISO week, newest first
  flake-count.py --self-test
"""
from __future__ import annotations

import datetime
import os
import subprocess
import sys
import tempfile
from collections import defaultdict
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402

FILE = ".config/flake-quarantine.toml"


def git(args, cwd):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True,
                          check=True).stdout


def entries(text: str) -> set[tuple[str, str]]:
    try:
        data = tomllib.loads(text)
    except tomllib.TOMLDecodeError:
        return set()
    # GitHub #7907 -- a `row` entry quarantines one row of a consolidated
    # matrix test, and is a flake of its own, apart from its test's other rows.
    return {(str(e.get("binary", "")),
             str(e.get("test", "")) + (f" row {e['row']}" if e.get("row") else ""))
            for e in data.get("quarantined", []) if isinstance(e, dict)}


def partial_clone(repo) -> bool:
    """A filtered clone fetches each commit's tree from the remote on demand,
    so walking a file's history costs a round trip per commit (the hosted
    fast job's checkout: killed at 120 s where a full clone takes 0.2 s)."""
    r = subprocess.run(["git", "config", "--get", "extensions.partialclone"], cwd=repo,
                       capture_output=True, text=True)
    return r.returncode == 0 and bool(r.stdout.strip())


def history(repo, path=FILE):
    """[(date, sha, set of entries after)] oldest first, for each commit on
    HEAD's first-parent line that touched `path`."""
    out = git(["log", "--first-parent", "--reverse", "--format=%H %cs", "--", path], repo)
    rows = []
    for line in out.splitlines():
        sha, day = line.split()
        try:
            text = git(["show", f"{sha}:{path}"], repo)
        except subprocess.CalledProcessError:
            text = ""  # the commit deleted the file
        rows.append((datetime.date.fromisoformat(day), sha, entries(text)))
    return rows


def count(rows, since=None):
    """{(iso_year, iso_week): {"added": [...], "removed": [...]}}."""
    weeks = defaultdict(lambda: {"added": [], "removed": []})
    prev: set = set()
    for day, _sha, now in rows:
        wk = day.isocalendar()[:2]
        if since is None or day >= since:
            weeks[wk]["added"] += sorted(now - prev)
            weeks[wk]["removed"] += sorted(prev - now)
        prev = now
    return dict(weeks), prev


def report(weeks, live) -> str:
    lines = ["| ISO week | flakes added | unquarantined |", "| --- | ---: | ---: |"]
    for (y, w) in sorted(weeks, reverse=True):
        a, r = weeks[(y, w)]["added"], weeks[(y, w)]["removed"]
        lines.append(f"| {y}-W{w:02d} | {len(a)} | {len(r)} |")
    lines.append("")
    lines.append(f"Quarantined now: {len(live)}.")
    return "\n".join(lines)


def self_test(quiet: bool = False) -> int:
    nros_clear_inherited_git_env()
    fails = []
    with tempfile.TemporaryDirectory() as t:
        repo = Path(t)

        def commit(day, body):
            (repo / ".config").mkdir(exist_ok=True)
            if body is None:
                (repo / FILE).unlink()
            else:
                (repo / FILE).write_text(body)
            env = {**os.environ, "GIT_COMMITTER_DATE": f"{day}T12:00:00Z",
                   "GIT_AUTHOR_DATE": f"{day}T12:00:00Z"}
            subprocess.run(["git", "add", "-A", ".config"], cwd=repo, check=True, env=env)
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit",
                            "-qm", day], cwd=repo, check=True, env=env)

        def e(*names):
            return "".join(f'[[quarantined]]\ntest = "{n}"\nbinary = "b"\n' for n in names)

        subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
        commit("2026-11-30", "# empty\n")       # 2026-W48
        commit("2026-12-01", e("a"))            # W49: +a
        commit("2026-12-02", e("a", "b"))       # W49: +b
        commit("2026-12-09", e("b"))            # W50: -a
        commit("2026-12-10", e("b", "c"))       # W50: +c
        weeks, live = count(history(repo))
        checks = [
            ("each entry counts once, in the ISO week it was added",
             [len(weeks[(2026, 49)]["added"]), len(weeks[(2026, 50)]["added"])] == [2, 1]),
            ("an entry that leaves is counted as unquarantined, in its week",
             weeks[(2026, 50)]["removed"] == [("b", "a")]),
            ("an entry kept across commits is not counted again",
             weeks[(2026, 50)]["added"] == [("b", "c")]),
            ("what is quarantined now is the last state", live == {("b", "b"), ("b", "c")}),
            ("a row entry is its own flake (GitHub #7907)",
             entries('[[quarantined]]\ntest = "t"\nbinary = "b"\nrow = "z/r"\n'
                     '[[quarantined]]\ntest = "t"\nbinary = "b"\n')
             == {("b", "t row z/r"), ("b", "t")}),
            ("--since leaves earlier weeks out",
             set(count(history(repo), datetime.date(2026, 12, 7))[0]) == {(2026, 50)}),
        ]
        not_partial = not partial_clone(repo)
        subprocess.run(["git", "config", "extensions.partialclone", "origin"], cwd=repo, check=True)
        checks.append(("a partial clone is recognised (its history would be fetched per commit)",
                       not_partial and partial_clone(repo)))
        subprocess.run(["git", "config", "--unset", "extensions.partialclone"], cwd=repo, check=True)
        commit("2026-12-11", None)
        checks.append(("a deleted file unquarantines everything in it",
                       count(history(repo))[1] == set()))
    for name, ok in checks:
        if not quiet or not ok:
            print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        if not ok:
            fails.append(name)
    if fails or not quiet:
        print(f"flake-count self-test: {'FAILED' if fails else 'OK'} ({len(checks)} checks)")
    return 1 if fails else 0


def main(argv):
    if argv[:1] == ["--self-test"]:
        return self_test()
    # The negative control on the normal path: a counter whose diff of
    # entries has drifted must not print a number.
    if self_test(quiet=True):
        print("flake-count: NOT RUN — its self-test failed (above).", file=sys.stderr)
        return 1
    since = None
    if "--since" in argv:
        since = datetime.date.fromisoformat(argv[argv.index("--since") + 1])
    if partial_clone(ROOT):
        print("flake-count: this is a partial (filtered) clone, so the quarantine's history "
              "would be fetched one commit at a time. Run it in a full clone.", file=sys.stderr)
        return 1
    weeks, live = count(history(ROOT), since)
    print(report(weeks, live))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
