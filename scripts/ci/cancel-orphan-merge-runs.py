#!/usr/bin/env python3
"""Cancel merge-group runs whose merge-queue entry is gone (`automation.yml` `orphans`, issue 3106).

A merge-group run outlives its entry. The entry leaves the queue when it is
ejected, dequeued by hand, or rebuilt because an entry ahead of it left. The
run that tested it keeps going, because GitHub does not cancel it and
`gate.yml` never cancels a merge-group run (cancelling one under a live entry
ejects pull requests that were never tested).

That orphan is not just wasted runner time. `gate.yml`'s concurrency group is
`gate-<ref>-merge_group`, and the queue names the ref after the PR number and
the BASE commit (`gh-readonly-queue/main/pr-N-<base sha>`). So an entry
re-enqueued at the same base gets the same ref, and its run waits PENDING
behind the orphan for a whole gate. Measured on 2026-12-04: #5399, #5437 and
#5444 were each dequeued and re-enqueued about two minutes into their run, and
#5399's new run started only at 03:37:21, three seconds after the orphan
finished at 03:37:18, about 45 minutes later.

The rule, for each merge-group run that has not completed:

  - its `head_sha` is the head commit of an entry in the queue: KEEP. That
    run is the entry's verdict;
  - it was created less than MIN_AGE_S ago: KEEP. This covers a lag between
    the queue's own view and the Actions API;
  - otherwise: CANCEL. No entry is waiting on it.

The runs are read BEFORE the entries. An entry exists before its run is
created, so any run listed whose entry is still queued finds that entry in the
later read. Reading the other way round could cancel the run of an entry
enqueued between the two reads.

If the queue cannot be read, nothing is cancelled and the job fails. An empty
read cannot be told apart from an empty queue, and treating it as empty would
cancel every live verdict.

`plan()` is a pure function, so every case is tested offline. `--run` is the
only mode that touches the network.

  cancel-orphan-merge-runs.py --run --repo OWNER/NAME [--dry-run]
      reads GH_TOKEN (cancels runs; needs actions:write) and QUEUE_TOKEN
      (reads the merge queue; the queue App's token)
  cancel-orphan-merge-runs.py --gate        (`just check cancel-orphan-merge-runs`)
  cancel-orphan-merge-runs.py --self-test   the cases alone; every mode runs them first
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from datetime import datetime, timezone
from typing import Any

MIN_AGE_S = 120
# Every status the Actions API reports for a run that has not completed.
OPEN_STATUSES = ("queued", "in_progress", "pending", "waiting", "requested")

QUEUE_QUERY = """
query($owner: String!, $name: String!, $branch: String!) {
  repository(owner: $owner, name: $name) {
    mergeQueue(branch: $branch) {
      entries(first: 100) { nodes { headCommit { oid } pullRequest { number } } }
    }
  }
}
"""


def age_s(created_at: str, now: datetime) -> float:
    t = datetime.fromisoformat(created_at.replace("Z", "+00:00"))
    return (now - t).total_seconds()


def plan(
    runs: list[dict[str, Any]], entry_heads: set[str], now: datetime
) -> list[tuple[dict[str, Any], str, str]]:
    """[(run, "keep"|"cancel", reason)] for every merge-group run that has not completed."""
    out = []
    for r in runs:
        if r.get("event") != "merge_group" or r.get("status") == "completed":
            continue
        if r["head_sha"] in entry_heads:
            out.append((r, "keep", "its entry is in the queue"))
        elif age_s(r["created_at"], now) < MIN_AGE_S:
            out.append((r, "keep", f"younger than {MIN_AGE_S} s"))
        else:
            out.append((r, "cancel", "no queue entry has this head commit"))
    return out


def parse_entries(doc: dict[str, Any]) -> set[str]:
    """The head commits of the queue's entries. Raises on any shape but a readable queue."""
    if doc.get("errors"):
        raise ValueError("GraphQL errors: %s" % json.dumps(doc["errors"])[:400])
    mq = doc["data"]["repository"]["mergeQueue"]
    if mq is None:
        raise ValueError("no merge queue on this branch")
    nodes = mq["entries"]["nodes"]
    if len(nodes) >= 100:
        # A page this full may be missing entries, and a missing entry's run
        # would read as an orphan.
        raise ValueError("100 or more queue entries; refusing to judge a partial read")
    return {n["headCommit"]["oid"] for n in nodes}


def gh(args: list[str], token: str) -> str:
    env = dict(os.environ, GH_TOKEN=token)
    p = subprocess.run(["gh", *args], capture_output=True, text=True, env=env)
    if p.returncode != 0:
        raise RuntimeError("gh %s: %s" % (" ".join(args[:3]), p.stderr.strip()[:400]))
    return p.stdout


def run(repo: str, dry_run: bool) -> int:
    act = os.environ.get("GH_TOKEN", "")
    queue = os.environ.get("QUEUE_TOKEN", "") or act
    if not act:
        print("::error::GH_TOKEN is not set")
        return 1
    owner, name = repo.split("/", 1)
    now = datetime.now(timezone.utc)
    # Runs first, then entries: see the module docstring.
    runs: dict[int, dict[str, Any]] = {}
    for st in OPEN_STATUSES:
        out = gh(
            ["api", f"repos/{repo}/actions/runs?event=merge_group&status={st}&per_page=100"],
            act,
        )
        for r in json.loads(out)["workflow_runs"]:
            runs[r["id"]] = r
    try:
        doc = json.loads(
            gh(
                [
                    "api", "graphql", "-f", "query=" + QUEUE_QUERY,
                    "-F", f"owner={owner}", "-F", f"name={name}", "-F", "branch=main",
                ],
                queue,
            )
        )
        heads = parse_entries(doc)
    except (RuntimeError, ValueError, KeyError, TypeError) as e:
        print(f"::error::could not read the merge queue, so nothing is cancelled: {e}")
        return 1
    print(f"{len(heads)} queue entr{'y' if len(heads) == 1 else 'ies'}, {len(runs)} open merge-group run(s)")
    bad = 0
    for r, verdict, why in plan(sorted(runs.values(), key=lambda r: r["id"]), heads, now):
        line = f"{verdict:6} {r['id']} {r['name']} {r['head_branch']} @ {r['head_sha'][:10]}: {why}"
        print(line)
        if verdict != "cancel" or dry_run:
            continue
        try:
            gh(["api", "-X", "POST", f"repos/{repo}/actions/runs/{r['id']}/cancel"], act)
        except RuntimeError as e:
            print(f"::warning::cancel of run {r['id']} failed: {e}")
            bad += 1
    return 1 if bad else 0


def self_test(quiet: bool = False) -> int:
    bad = 0
    now = datetime(2026, 12, 4, 6, 0, tzinfo=timezone.utc)

    def chk(name: str, ok: bool) -> None:
        nonlocal bad
        if not ok:
            bad += 1
            print(f"cancel-orphan-merge-runs self-test: FAIL {name}")

    def r(i: int, sha: str, mins_ago: float, status: str = "in_progress", event: str = "merge_group"):
        t = now.timestamp() - mins_ago * 60
        return {
            "id": i, "name": "gate", "event": event, "status": status, "head_sha": sha,
            "head_branch": f"gh-readonly-queue/main/pr-{i}-base",
            "created_at": datetime.fromtimestamp(t, timezone.utc).isoformat().replace("+00:00", "Z"),
        }

    def verdicts(runs, heads):
        return {x["id"]: v for x, v, _ in plan(runs, heads, now)}

    # The 2026-12-04 #5444 shape: the orphan and the re-enqueued run share a
    # ref; only the live entry's head commit is in the queue.
    v = verdicts([r(1, "c332", 7), r(2, "bb0f", 5, "pending")], {"bb0f"})
    chk("an orphan whose entry left is cancelled", v.get(1) == "cancel")
    chk("the re-enqueued entry's pending run is kept", v.get(2) == "keep")
    chk("a young run with no entry is kept", verdicts([r(3, "aaaa", 1)], set()).get(3) == "keep")
    chk("a run at exactly MIN_AGE_S is cancelled",
        verdicts([r(4, "aaaa", MIN_AGE_S / 60)], set()).get(4) == "cancel")
    chk("a completed run is ignored", verdicts([r(5, "aaaa", 60, "completed")], set()) == {})
    chk("a non-merge-group run is ignored",
        verdicts([r(6, "aaaa", 60, event="pull_request")], set()) == {})
    chk("every open status is judged",
        all(verdicts([r(7, "x", 60, s)], set()).get(7) == "cancel" for s in OPEN_STATUSES))

    # The queue read fails closed: every unreadable shape raises.
    good = {"data": {"repository": {"mergeQueue": {"entries": {"nodes": [
        {"headCommit": {"oid": "bb0f"}, "pullRequest": {"number": 5444}}]}}}}}
    chk("a readable queue parses", parse_entries(good) == {"bb0f"})
    for label, doc in [
        ("GraphQL errors", {"errors": [{"message": "Resource not accessible"}], "data": None}),
        ("no merge queue", {"data": {"repository": {"mergeQueue": None}}}),
        ("a full page", {"data": {"repository": {"mergeQueue": {"entries": {"nodes": [
            {"headCommit": {"oid": str(i)}, "pullRequest": {"number": i}} for i in range(100)]}}}}}),
    ]:
        try:
            parse_entries(doc)
            chk(f"{label} refuses", False)
        except (ValueError, KeyError, TypeError):
            pass

    if not quiet or bad:
        print("cancel-orphan-merge-runs self-test: %s" % ("ok" if not bad else f"FAILED ({bad})"))
    return 1 if bad else 0


def main(argv: list[str]) -> int:
    import argparse

    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    g = p.add_mutually_exclusive_group(required=True)
    g.add_argument("--self-test", action="store_true")
    g.add_argument("--gate", action="store_true")
    g.add_argument("--run", action="store_true")
    p.add_argument("--repo")
    p.add_argument("--dry-run", action="store_true", help="with --run: read and plan, cancel nothing")
    a = p.parse_args(argv)
    if a.self_test:
        return self_test()
    # Always: a sweep whose rule is wrong must not cancel anything.
    if self_test(quiet=True):
        return 1
    if a.gate:
        print(f"cancel-orphan-merge-runs OK: keeps a run whose head is a queue entry, or younger than {MIN_AGE_S} s")
        return 0
    if not a.repo:
        p.error("--run needs --repo")
    return run(a.repo, a.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
