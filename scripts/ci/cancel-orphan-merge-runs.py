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
  - its ref names no pull request: KEEP;
  - its pull request MERGED: KEEP. `queue`'s L3 is advisory and outlives the
    merge on purpose; its red is posted to the pull requests it built;
  - otherwise: CANCEL. The entry left the queue unmerged, and nothing is
    waiting on the run. A run with no unfinished job left gets a FORCE-cancel
    (`cancel_kind`): a plain cancel acts on jobs and leaves such a run open.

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
      reads GH_TOKEN (cancels runs, needs actions:write; files the issue,
      needs issues:write), QUEUE_TOKEN (reads the merge queue; the queue
      App's token) and RUN_URL

A red sweep files ONE issue under ISSUE_TITLE and adds nothing while it is
open (`report_action`): `automation.yml` is exempt from lane-triage, and the
job runs every 10 minutes.
  cancel-orphan-merge-runs.py --gate        (rule `cancel-orphan-merge-runs` of `just check workflow-lint`)
  cancel-orphan-merge-runs.py --self-test   the cases alone; every mode runs them first
"""

from __future__ import annotations

import json
import re
import os
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
import gh_retry  # noqa: E402  issue 3102: a GitHub 5xx is retried, a 4xx never

MIN_AGE_S = 120
# A read that GitHub answered with no verdict (a 5xx after gh_retry's own
# attempts, or GraphQL `data: null` with no `errors`) is retried this many times
# in all, TRANSIENT_WAIT_S apart. Still transient, the run WARNS and exits 0:
# it cancelled nothing, the next sweep is ten minutes away, and a red run files
# the sweep's issue (2026-12-04 12:14Z, #5485: one `data: null`, the next five
# runs green). A refusal GitHub states (auth, schema, `errors`) stays red.
TRANSIENT_READS = 3
TRANSIENT_WAIT_S = 10
TRANSIENT = "transient: "

# The one issue a red sweep files (`report_action`).
ISSUE_TITLE = "automation.yml `orphans`: the orphaned merge-run sweep is red"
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


def pr_of(head_branch: str) -> int | None:
    """`gh-readonly-queue/main/pr-5444-<base sha>` -> 5444; the ref is the only place it appears."""
    m = re.match(r"gh-readonly-queue/[^/]+/pr-(\d+)-[0-9a-f]+$", head_branch or "")
    return int(m.group(1)) if m else None


def plan(
    runs: list[dict[str, Any]], entry_heads: set[str], now: datetime, merged: set[int]
) -> list[tuple[dict[str, Any], str, str]]:
    """[(run, "keep"|"cancel", reason)] for every merge-group run that has not completed.

    `merged` holds the pull requests, among these runs' refs, that have merged."""
    out = []
    for r in runs:
        if r.get("event") != "merge_group" or r.get("status") == "completed":
            continue
        n = pr_of(r.get("head_branch", ""))
        if r["head_sha"] in entry_heads:
            out.append((r, "keep", "its entry is in the queue"))
        elif age_s(r["created_at"], now) < MIN_AGE_S:
            out.append((r, "keep", f"younger than {MIN_AGE_S} s"))
        elif n is None:
            out.append((r, "keep", "no pull request number in its ref"))
        elif n in merged:
            # `queue`'s L3 is advisory and outlives the merge on purpose: its
            # red is posted to the pull requests it built (queue-l3-advisory.sh).
            out.append((r, "keep", f"#{n} merged; an advisory run reports after the merge"))
        else:
            out.append((r, "cancel", f"no queue entry has this head commit, and #{n} did not merge (it left the queue, or its group was rebuilt)"))
    return out


class Transient(Exception):
    """GitHub gave no verdict: retry later, and do not turn the run red."""


def parse_entries(doc: dict[str, Any]) -> set[str]:
    """The head commits of the queue's entries. Raises on any shape but a readable
    queue: `Transient` when GitHub answered without a verdict, else ValueError."""
    if doc.get("errors"):
        raise ValueError("GraphQL errors: %s" % json.dumps(doc["errors"])[:400])
    if doc.get("data") is None:
        raise Transient("GraphQL answered `data: null` with no `errors`")
    mq = doc["data"]["repository"]["mergeQueue"]
    if mq is None:
        raise ValueError("no merge queue on this branch")
    nodes = mq["entries"]["nodes"]
    if len(nodes) >= 100:
        # A page this full may be missing entries, and a missing entry's run
        # would read as an orphan.
        raise ValueError("100 or more queue entries; refusing to judge a partial read")
    # An entry still QUEUED behind the batch being tested has no merge group
    # yet, so `headCommit` is null and no run can be its verdict. Indexing it
    # crashed every sweep that ran while the queue held more entries than one
    # batch ("'NoneType' object is not subscriptable", 2026-12-04 12:14Z, #5485).
    return {n["headCommit"]["oid"] for n in nodes if n.get("headCommit")}


def gh(args: list[str], token: str) -> str:
    env = dict(os.environ, GH_TOKEN=token)
    p = gh_retry.run(args, runner=lambda cmd, **kw: subprocess.run(cmd, env=env, **kw))
    if p.returncode != 0:
        msg = "gh %s: %s" % (" ".join(args[:3]), p.stderr.strip()[:400])
        if gh_retry.is_server_error(p.stderr):
            raise Transient(msg)
        raise RuntimeError(msg)
    return p.stdout


def read_queue(read, tries: int = TRANSIENT_READS, wait=time.sleep) -> set[str]:
    """`parse_entries(read())`, retried while GitHub gives no verdict."""
    for i in range(tries):
        try:
            return parse_entries(read())
        except Transient:
            if i == tries - 1:
                raise
            wait(TRANSIENT_WAIT_S)
    raise AssertionError("unreachable")


def is_transient_only(problems: list[str]) -> bool:
    """Every problem is GitHub withholding a verdict, so the run warns, not fails."""
    return bool(problems) and all(p.startswith(TRANSIENT) for p in problems)


def sweep(repo: str, act: str, queue: str, dry_run: bool) -> list[str]:
    """Cancel the orphans. Returns the problems, empty when the sweep ran clean."""
    owner, name = repo.split("/", 1)
    now = datetime.now(timezone.utc)
    # Runs first, then entries: see the module docstring.
    runs: dict[int, dict[str, Any]] = {}
    try:
        for st in OPEN_STATUSES:
            out = gh(
                ["api", f"repos/{repo}/actions/runs?event=merge_group&status={st}&per_page=100"],
                act,
            )
            for r in json.loads(out)["workflow_runs"]:
                runs[r["id"]] = r
    except Transient as e:
        return [f"{TRANSIENT}could not list the merge-group runs, so nothing is cancelled: {e}"]
    except (RuntimeError, ValueError, KeyError) as e:
        return [f"could not list the merge-group runs, so nothing is cancelled: {e}"]
    try:
        heads = read_queue(lambda: json.loads(
            gh(
                [
                    "api", "graphql", "-f", "query=" + QUEUE_QUERY,
                    "-F", f"owner={owner}", "-F", f"name={name}", "-F", "branch=main",
                ],
                queue,
            )
        ))
    except Transient as e:
        return [f"{TRANSIENT}could not read the merge queue, so nothing is cancelled: {e}"]
    except (RuntimeError, ValueError, KeyError, TypeError) as e:
        return [f"could not read the merge queue, so nothing is cancelled: {e}"]
    print(f"{len(heads)} queue entr{'y' if len(heads) == 1 else 'ies'}, {len(runs)} open merge-group run(s)")
    # Only the runs that would otherwise be cancelled need their pull request's state.
    candidates = {pr_of(r["head_branch"]) for r, v, _ in plan(list(runs.values()), heads, now, set())
                  if v == "cancel"}
    merged = set()
    try:
        for n in sorted(c for c in candidates if c is not None):
            if json.loads(gh(["api", f"repos/{repo}/pulls/{n}"], act)).get("merged"):
                merged.add(n)
    except (RuntimeError, ValueError) as e:
        return [f"could not read a pull request's merge state, so nothing is cancelled: {e}"]
    problems = []
    for r, verdict, why in plan(sorted(runs.values(), key=lambda r: r["id"]), heads, now, merged):
        print(f"{verdict:6} {r['id']} {r['name']} {r['head_branch']} @ {r['head_sha'][:10]}: {why}")
        if verdict != "cancel":
            continue
        try:
            jobs = json.loads(gh(["api", f"repos/{repo}/actions/runs/{r['id']}/jobs?per_page=100"],
                                 act))["jobs"]
            how = cancel_kind(jobs)
            print(f"       {how}: {sum(j.get('status') != 'completed' for j in jobs)} unfinished job(s)")
            if not dry_run:
                gh(["api", "-X", "POST", f"repos/{repo}/actions/runs/{r['id']}/{how}"], act)
        except (RuntimeError, ValueError, KeyError) as e:
            problems.append(f"cancel of run {r['id']} failed: {e}")
    return problems


def cancel_kind(jobs: list[dict[str, Any]]) -> str:
    """`cancel`, or `force-cancel` for a run with no unfinished job left.

    A plain cancel is carried out by cancelling the run's jobs. A run whose
    jobs have all completed while the run itself has not has nothing for it
    to act on, and stays open. Measured on 2026-12-04: the #5444 orphan
    (47277170677) ignored a plain cancel in exactly that state until it was
    force-cancelled. A sweep that only ever cancels plainly would retry it
    every 10 minutes and never close it."""
    return "force-cancel" if all(j.get("status") == "completed" for j in jobs) else "cancel"


def report_action(open_number: int | None) -> str:
    """What a red sweep does about its issue. This job runs every 10 minutes,
    and `automation.yml` is exempt from lane-triage, so the job files its own
    issue: ONE, under a fixed title. While that issue is open, a later red
    adds nothing to it; a comment per run would be 144 a day."""
    return "create" if open_number is None else "none"


def report(repo: str, token: str, problems: list[str], run_url: str) -> None:
    import importlib.util

    spec = importlib.util.spec_from_file_location(
        "lane_triage", os.path.join(os.path.dirname(os.path.abspath(__file__)), "lane-triage.py")
    )
    lt = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(lt)
    os.environ["GH_TOKEN"] = token
    n = lt.open_issue_number(repo, ISSUE_TITLE)
    if report_action(n) == "none":
        print(f"the sweep's issue #{n} is already open; nothing added")
        return
    body = (
        "`automation.yml` job `orphans` (issue 3106) went red and cancelled nothing.\n\n"
        + "\n".join(f"- {p}" for p in problems)
        + f"\n\nFirst red run: {run_url}\n\n"
        "Later reds add nothing here while this issue is open; close it once the "
        "job is green, and the next red files a new one."
    )
    out = lt.gh(["issue", "create", "--repo", repo, "--title", ISSUE_TITLE, "--body", body,
                 "--label", "A-ci", "--label", "A-infra"], False, mutate=True)
    print("filed " + out.strip())


def run(repo: str, dry_run: bool) -> int:
    act = os.environ.get("GH_TOKEN", "")
    if not act:
        print("::error::GH_TOKEN is not set")
        return 1
    queue = os.environ.get("QUEUE_TOKEN", "")
    problems = []
    if not queue:
        problems.append("the queue App's token was not minted; the queue was read with GITHUB_TOKEN")
        queue = act
    found = sweep(repo, act, queue, dry_run)
    if not found:
        for p in problems:
            print(f"::warning::{p}")
        return 0
    if is_transient_only(found):
        for p in problems + found:
            print(f"::warning::{p}")
        print("cancelled nothing; GitHub gave no verdict, and the next sweep reads again")
        return 0
    problems += found
    for p in problems:
        print(f"::error::{p}")
    if not dry_run:
        report(repo, act, problems, os.environ.get("RUN_URL", "(no run URL)"))
    return 1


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
            "head_branch": f"gh-readonly-queue/main/pr-{i}-ab12cd",
            "created_at": datetime.fromtimestamp(t, timezone.utc).isoformat().replace("+00:00", "Z"),
        }

    def verdicts(runs, heads, merged=frozenset()):
        return {x["id"]: v for x, v, _ in plan(runs, heads, now, set(merged))}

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

    # The 2026-12-04 #5430 shape: `queue`'s advisory L3 still running after
    # its pull request merged. Its entry is gone, and it must not be cancelled.
    chk("a merged pull request's run is kept",
        verdicts([r(5430, "1007", 40)], set(), {5430}).get(5430) == "keep")
    odd = r(8, "x", 60)
    odd["head_branch"] = "main"
    chk("a run whose ref names no pull request is kept", verdicts([odd], set()).get(8) == "keep")
    chk("pr_of parses the queue ref",
        pr_of("gh-readonly-queue/main/pr-5444-eefe31f001d378d8aacf8b842ac00bf47a917e0b") == 5444)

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

    chk("a run with an unfinished job is cancelled plainly",
        cancel_kind([{"status": "completed"}, {"status": "in_progress"}]) == "cancel")
    chk("a run with no unfinished job is force-cancelled (the #5444 orphan)",
        cancel_kind([{"status": "completed"}, {"status": "completed"}]) == "force-cancel")
    chk("a run with no jobs at all is force-cancelled", cancel_kind([]) == "force-cancel")
    chk("a red sweep with no open issue files one", report_action(None) == "create")
    chk("a red sweep with an open issue adds nothing", report_action(3107) == "none")

    # 2026-12-04 12:14Z (#5485): GraphQL `data: null` with no errors is
    # transient, retried, and at worst a warning; a stated error stays red.
    try:
        parse_entries({"data": None})
        chk("a `data: null` read is transient", False)
    except Transient:
        pass
    except Exception:  # noqa: BLE001
        chk("a `data: null` read is transient, not an error", False)
    try:
        parse_entries({"errors": [{"message": "Resource not accessible by integration"}],
                       "data": None})
        chk("an auth error is refused", False)
    except Transient:
        chk("an auth error is not transient: it stays red", False)
    except ValueError:
        pass
    behind = {"data": {"repository": {"mergeQueue": {"entries": {"nodes": [
        {"headCommit": {"oid": "bb0f"}, "pullRequest": {"number": 5444}},
        {"headCommit": None, "pullRequest": {"number": 5469}}]}}}}}
    try:
        chk("an entry queued behind the batch (no headCommit yet) is skipped",
            parse_entries(behind) == {"bb0f"})
    except Exception as e:  # noqa: BLE001
        chk(f"an entry queued behind the batch crashed the read: {e!r}", False)
    answers = iter([{"data": None}, good])
    waited = []
    try:
        chk("a transient read is retried and then succeeds",
            read_queue(lambda: next(answers), wait=waited.append) == {"bb0f"}
            and len(waited) == 1)
    except Exception as e:  # noqa: BLE001
        chk(f"a transient read is retried, not raised: {e!r}", False)
    try:
        read_queue(lambda: {"data": None}, wait=lambda _s: None)
        chk("a read that stays transient raises Transient", False)
    except Transient:
        pass
    chk("only transient problems warn", is_transient_only([TRANSIENT + "x"]))
    chk("a real problem beside a transient one is red",
        not is_transient_only([TRANSIENT + "x", "cancel of run 1 failed"]))
    chk("no problems is not 'transient only'", not is_transient_only([]))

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
        print(f"cancel-orphan-merge-runs OK: cancels only a run older than {MIN_AGE_S} s whose head is no queue entry "
              "and whose pull request did not merge; a red sweep files one issue")
        return 0
    if not a.repo:
        p.error("--run needs --repo")
    return run(a.repo, a.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
