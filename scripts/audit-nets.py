#!/usr/bin/env python3
"""Run the codebase audit's detection nets, and show a reader only what changed.

The nets live in ONE place: the `nets:` list in each guideline's frontmatter
(`docs/guidelines/NNNN-slug.md`, RFC-0147 D6). This script reads them through
`scripts/guidelines.py`, so adding a net to a guideline is all it takes; it
never carries a copy, and the generated checklist index shows only a count.

    python3 scripts/audit-nets.py                       # every net's count
    python3 scripts/audit-nets.py --since <sha>         # + hits in changed files
    python3 scripts/audit-nets.py --since <sha> --hits  # print those hit lines
    python3 scripts/audit-nets.py --only GL-0012,G2     # restrict (GL id or legacy id)
    python3 scripts/audit-nets.py --self-test
    python3 scripts/audit-nets.py --check               # the gate: every net runs

`--since` takes the `Baseline commit:` of the previous findings log. A hit
counts as CHANGED when its file differs between that commit and the worktree
(committed or not), which is the only part of a net worth a reader's tokens;
the totals are printed so a count that moved with no changed file is visible
too. Only commands starting `git grep ` are run, whatever a file says.
"""

import argparse
import os
import re
import shlex
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import guidelines  # noqa: E402  (scripts/guidelines.py, the one reader)


def extract(gl):
    """`[(label, legacy ids, command)]` in guideline order. Only `git grep`
    commands are kept: a net is never an arbitrary shell command."""
    nets = []
    for g in sorted(gl, key=lambda x: x.meta["guideline"]):
        for cmd in g.meta.get("nets") or []:
            if isinstance(cmd, str) and cmd.startswith("git grep "):
                nets.append((g.id, tuple(g.meta.get("legacy") or []), cmd))
    return nets


def all_nets(root):
    from pathlib import Path

    return extract(guidelines.load(Path(root)))


def run_net(cmd, root):
    """Hit lines `path:line:text` of one net (git grep exits 1 on no match)."""
    proc = subprocess.run(
        shlex.split(cmd), cwd=root, capture_output=True, text=True, check=False
    )
    if proc.returncode not in (0, 1):
        raise RuntimeError(f"net failed (rc={proc.returncode}): {cmd}\n{proc.stderr}")
    return [line for line in proc.stdout.splitlines() if line]


def changed_files(since, root):
    """Paths that differ between `since` and the worktree, plus untracked."""
    diff = subprocess.run(
        ["git", "diff", "--name-only", since],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.split()
    untracked = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard"],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.split()
    return set(diff) | set(untracked)


def self_test():
    """The extractor binds nets to guidelines and drops non-`git grep` spans."""
    class G:
        def __init__(self, n, legacy, nets):
            self.meta = {"guideline": n, "legacy": legacy, "nets": nets}
            self.id = f"GL-{n:04d}"

    got = extract([
        G(12, ["G2"], ["git grep -nE 'a|b' -- examples", "rm -rf /"]),
        G(3, [], ["git grep -n 'x' -- cmake"]),
    ])
    want = [
        ("GL-0003", (), "git grep -n 'x' -- cmake"),
        ("GL-0012", ("G2",), "git grep -nE 'a|b' -- examples"),
    ]
    if got != want:
        raise SystemExit(f"audit-nets self-test: extracted {got!r}, expected {want!r}")
    real = all_nets(repo_root())
    if not real:
        raise SystemExit("audit-nets self-test: no nets found in docs/guidelines/")
    print(f"audit-nets self-test: OK ({len(real)} nets in the guidelines)")


def repo_root():
    return subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


def main():
    ap = argparse.ArgumentParser(description="Run the codebase audit's detection nets.")
    ap.add_argument("--since", help="baseline commit (the last findings log's)")
    ap.add_argument("--hits", action="store_true", help="print changed-file hit lines")
    ap.add_argument("--only", help="comma-separated GL ids or legacy ids, e.g. GL-0012,G2")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--check", action="store_true", help="gate: every net runs")
    args = ap.parse_args()
    # The extractor's negative control runs on every invocation, so no mode
    # ships it unexercised.
    self_test()
    if args.self_test:
        return 0
    if args.check:
        # The gate: every net in the checklist parses and runs. A net with a
        # typo would otherwise read as "0 hits" — the vacuous-pass shape.
        root = repo_root()
        nets = all_nets(root)
        for _item, _legacy, cmd in nets:
            run_net(cmd, root)
        print(f"audit-nets: OK ({len(nets)} nets run)")
        return 0

    root = repo_root()
    nets = all_nets(root)
    if args.only:
        keep = {i.strip() for i in args.only.split(",")}
        nets = [n for n in nets if n[0] in keep or keep & set(n[1])]
    changed = changed_files(args.since, root) if args.since else None

    print(f"{'item':7} {'total':>6} {'changed':>8}  net")
    for item, _legacy, cmd in nets:
        hits = run_net(cmd, root)
        fresh = [
            h for h in hits if changed is not None and h.split(":", 1)[0] in changed
        ]
        col = f"{len(fresh):>8}" if changed is not None else f"{'-':>8}"
        print(f"{item:7} {len(hits):>6} {col}  {cmd}")
        if args.hits:
            for h in fresh:
                print(f"      {h}")
    if changed is not None:
        print(f"\n{len(changed)} file(s) changed since {args.since}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
