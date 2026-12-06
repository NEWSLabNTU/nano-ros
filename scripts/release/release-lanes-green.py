#!/usr/bin/env python3
"""Refuse a release whose commit the slow lanes have not passed (phase-567 W1).

A release is cut only from a commit that every slow lane passed, or from a
descendant of one whose every change since is documentation. "Every" is the
user's rule (any red nightly blocks a release), so the TOOL enforces it: every
scheduled workflow is either a lane below or named in NOT_LANES with a reason,
and the self-test fails a scheduled workflow that is neither.
"Documentation" is `scripts/ci/gate-tier.py`'s own `tier()` predicate,
imported, never a second spelling (the changelog audit uses the same one).

  LANES     nightly    nightly.yml, the whole run's conclusion
            tier 1     run-matrix.yml, job `tier 1 (cells)`
            tier 2     run-matrix.yml, job `tier 2 (1-wise matrix)`
            host-tests host-tests.yml, the whole run's conclusion
            live-peer  live-peer.yml, the whole run's conclusion
  COVERAGE  every `.github/workflows/*.yml` with a `schedule:` trigger is in
            LANES or in NOT_LANES (with its reason), never both, and every
            NOT_LANES entry names a scheduled workflow that exists.
            Scheduled runs on `main`, as `record-lane-runs.py` reads them.
  DISPATCH  a `workflow_dispatch` run counts too (user ruling 2026-11-24), but
            only when it ran on `main` AT THE COMMIT ITSELF (never a docs-only
            ancestor) and EVERY job of it is green: a dispatch may narrow what
            a lane runs, so a skipped or absent job refuses it. A branch
            dispatch never counts here; on a release branch, see BRANCH.
  QUALIFIES a run whose head IS the commit, or is an ancestor of it with only
            documentation changed since (by `git diff --name-only`). So this
            needs the full history; `release-nros.yml` checks out with
            `fetch-depth: 0` for it.
  WHICH     on a release branch, `release-branch-frozen.py` (W2) names the
            commits: its first cut and each cherry-pick's source on main, each
            measured where it landed. This is the fallback when BRANCH has no
            green dispatch on the release head.
  BRANCH    RFC-0148 D2 / phase-595 W4 (user ruling 2026-12-02, first used by
            nros12): with `--branch release/<x> --head <sha>`, the release is
            measured ON ITS BRANCH. Every lane passes when it has a
            `workflow_dispatch` run on that branch AT THAT EXACT HEAD with the
            run and every job green. That is the commit being released, so it
            covers the cut and every cherry-pick at once, and a fix needs no
            evidence on a main that has moved on. If any lane lacks such a run,
            the per-commit measurement below decides, as before.
  PASSES    a lane passes when ANY qualifying run of it is green. A refusal
            names the lane, the newest run it read and why that run did not
            count (red, not an ancestor, or code changed since).

  release-lanes-green.py --repo OWNER/NAME --sha <sha> [--sha …] [--shas-from FILE]
                         every commit named must pass (needs `gh`, GH_TOKEN)
  release-lanes-green.py --self-test                     (`just check release-lanes-green`)

Every invocation runs the self-test first (check-gate-selftests), and a
release is refused if it fails: a broken refusal would let anything through.
"""

from __future__ import annotations

import argparse
import contextlib
import importlib.util
import io
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "lib"))
import gh_retry  # noqa: E402
from gh_retry import gh_json  # noqa: E402  (issue 3102: a GitHub 5xx is retried, a 4xx never)
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
from git_history import UNKNOWN, ancestry  # noqa: E402  (a NO from a shallow clone is not a verdict)

# (name, workflow file, job name or None for the whole run)
LANES = (
    ("nightly", "nightly.yml", None),
    ("tier 1", "run-matrix.yml", "tier 1 (cells)"),
    ("tier 2", "run-matrix.yml", "tier 2 (1-wise matrix)"),
    ("host-tests", "host-tests.yml", None),
    ("live-peer", "live-peer.yml", None),
)
# Scheduled workflows that are NOT a release lane, each with why. A new
# scheduled workflow must land in LANES or here: `coverage()` refuses one that
# is in neither, so a new nightly cannot silently fall outside the release rule.
NOT_LANES = {
    "nightly-prune.yml": "RFC-0148 D1 housekeeping (phase-595 W3): deletes nightlies past the "
                         "30-day window and tests no commit",
    "runner-watchdog.yml": "infrastructure: polls the self-hosted runners every 15 min and "
                           "tests no commit",
    "automation.yml": "repository plumbing (phase-559 W8): the pull-request verdict sweep and "
                      "the monthly roadmap audit judge no code",
    "issues-mirror.yml": "repository plumbing (#5208 W11c): copies the GitHub issues to the "
                         "issues-mirror branch every 10 min and tests no commit",
    "weekly.yml": "a WEEKLY advisory cadence (Sunday, user ruling 2026-11-13) that gates "
                  "nothing; the release rule is about the nightly cadence",
    "release-nightly.yml": "its schedule runs only the stale-nightly watch (RFC-0148 D1): it "
                           "builds and tests no commit, and files its own `Missed nightly` issue",
}
WORKFLOWS = HERE.parent.parent / ".github" / "workflows"
LIMIT = 30


def _gate_tier():
    spec = importlib.util.spec_from_file_location("gate_tier", HERE.parent / "ci" / "gate-tier.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


GATE_TIER = _gate_tier()


def git(args, cwd):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)


def relation(head, sha, cwd, included):
    """Why a run on `head` does or does not stand for `sha`: (ok, reason)."""
    if head == sha:
        return True, "the release commit itself"
    a = ancestry(cwd, head, sha)
    if a is UNKNOWN:
        return False, (f"cannot tell whether {head[:10]} is an ancestor of {sha[:10]} "
                       "(truncated history: release-nros.yml checks out with fetch-depth 0)")
    if not a:
        return False, f"{head[:10]} is not an ancestor of {sha[:10]}"
    p = git(["diff", "--name-only", head, sha], cwd)
    if p.returncode != 0:
        return False, f"git diff {head[:10]} {sha[:10]} failed: {p.stderr.strip()}"
    paths = [x for x in p.stdout.splitlines() if x]
    t, why = GATE_TIER.tier(paths, included)
    if t != "docs":
        return False, f"code changed since {head[:10]}: {why}"
    return True, f"{len(paths)} documentation path(s) since {head[:10]}"


def scheduled_workflows(wf_dir):
    """File names of the workflows in `wf_dir` that a `schedule:` event triggers."""
    out = set()
    for f in sorted(Path(wf_dir).glob("*.y*ml")):
        on = False
        for line in f.read_text().splitlines():
            if re.match(r"^(on|\"on\"|'on'):", line):
                on = True
                continue
            if on and line and not line[0].isspace() and not line.startswith("#"):
                on = False
            if on and re.match(r"^\s+schedule:\s*(#.*)?$", line):
                out.add(f.name)
    return out


def coverage(wf_dir, lanes=None, not_lanes=None):
    """Problems with the lane set's reach over the scheduled workflows: [str]."""
    lanes = LANES if lanes is None else lanes
    not_lanes = NOT_LANES if not_lanes is None else not_lanes
    lane_files = {wf for _, wf, _ in lanes}
    sched = scheduled_workflows(wf_dir)
    bad = []
    for wf in sorted(sched - lane_files - set(not_lanes)):
        bad.append(f"{wf} runs on a schedule and is neither a release lane (LANES) nor listed in "
                   "NOT_LANES with a reason, so a red run of it would not block a release")
    for wf in sorted(lane_files & set(not_lanes)):
        bad.append(f"{wf} is both a release lane and in NOT_LANES")
    for wf in sorted(set(not_lanes) - sched):
        bad.append(f"NOT_LANES names {wf}, which is not a scheduled workflow (stale entry)")
    for wf in sorted(lane_files - sched):
        bad.append(f"LANES reads {wf}, which is not a scheduled workflow, so it has no "
                   "scheduled run to read")
    for wf, why in not_lanes.items():
        if not why.strip():
            bad.append(f"NOT_LANES entry {wf} gives no reason")
    return bad


def run_conclusion(run, jobs_of):
    """The run's conclusion, except that a CANCELLED run whose every job
    finished `success` is `success`.

    A cancel that lands after the last job finished (or on a job that went on
    to pass) leaves GitHub's run conclusion `cancelled` with nothing failed or
    skipped, and GitHub refuses to re-run such a run because no job failed. The
    jobs are the verdict here; the run conclusion only records the request.
    Measured: run-matrix 46785626571 (nros12 re-cut 9), cancelled to stop a
    fixture build filling a runner's disk, ended with all 7 jobs `success`.
    A cancelled run with ANY job not `success`, or with no jobs, stays
    `cancelled`.
    """
    concl = run.get("conclusion") or "none"
    if concl != "cancelled":
        return concl
    jobs = jobs_of(run["databaseId"])
    if jobs and all(j.get("conclusion") == "success" for j in jobs):
        return "success"
    return concl


def lane_verdict(run, job, jobs_of):
    """`success`, `failure`, … for this lane in this run."""
    if job is None:
        return run_conclusion(run, jobs_of)
    for j in jobs_of(run["databaseId"]):
        if j.get("name") == job:
            return j.get("conclusion") or "none"
    return "absent"


def lane_jobs_bar(run, name, job, jobs_of):
    """Why this run's jobs cannot count for lane `name`, or None when they can.

    A whole-run lane (`job` None) needs the run AND every job green. A lane
    that is one job of a shared run is judged by ITS OWN jobs: `job` itself,
    which must be present, plus its `<name> — …` verdict job when the
    workflow reports one. Another lane's job in the same run does not count
    for or against it (user ruling 2026-12-06): the pairwise job's red in a
    run-matrix dispatch says nothing about the tier 1 job beside it, and a
    scheduled run was already read this way (`lane_verdict`). A SKIPPED or
    cancelled own job is not green, so it still refuses its own lane.
    """
    jobs = jobs_of(run["databaseId"])
    if job is None:
        if run_conclusion(run, jobs_of) != "success":
            return f"concluded `{run.get('conclusion')}`"
        bad = [f"{j.get('name')}={j.get('conclusion')}" for j in jobs
               if j.get("conclusion") != "success"]
        if bad:
            return f"not every job is green ({', '.join(bad[:3])})"
        return None
    own = [j for j in jobs
           if j.get("name") == job or (j.get("name") or "").startswith(f"{name} — ")]
    if not any(j.get("name") == job for j in own):
        return f"it has no `{job}` job"
    bad = [f"{j.get('name')}={j.get('conclusion')}" for j in own
           if j.get("conclusion") != "success"]
    if bad:
        return f"not every {name} job is green ({', '.join(bad[:3])})"
    return None


def dispatch_bar(run, sha, name, job, jobs_of):
    """Why a dispatched run cannot count for `sha` on lane `name`, or None.

    A scheduled run passes through (None). A dispatch counts only on `main`, at
    the commit itself, with the lane's own jobs green (`lane_jobs_bar`).
    """
    if run.get("event", "schedule") == "schedule":
        return None
    if run.get("event") != "workflow_dispatch":
        return f"a `{run.get('event')}` run is not lane evidence"
    if run.get("headBranch", "main") != "main":
        return f"a dispatch on `{run.get('headBranch')}`, not main"
    if run["headSha"] != sha:
        return (f"a dispatch counts only at the commit itself, and this one ran on "
                f"{run['headSha'][:10]}")
    bar = lane_jobs_bar(run, name, job, jobs_of)
    return f"the dispatch: {bar}" if bar else None


def branch_decide(branch, head, branch_runs_of, jobs_of):
    """[(lane, ok, message)] for a release measured on its branch (W4).

    A lane passes only on a `workflow_dispatch` run on `branch` whose head IS
    `head`, with the lane's own jobs green (`lane_jobs_bar`; `run_conclusion`
    reads a cancel that left every job green as green).
    """
    out = []
    for name, wf, job in LANES:
        hit, seen = None, None
        for run in branch_runs_of(wf, branch):  # newest first
            if run.get("event") != "workflow_dispatch" or run.get("headBranch") != branch:
                continue
            if run.get("headSha") != head:
                seen = seen or (run, f"ran on {run['headSha'][:10]}, not the head {head[:10]}")
                continue
            bar = lane_jobs_bar(run, name, job, jobs_of)
            if bar:
                seen = seen or (run, bar)
                continue
            hit = run
            break
        if hit:
            out.append((name, True, f"{name}: green in dispatched run {hit['databaseId']} on "
                                    f"{branch} at its head {head[:10]}"))
        elif seen:
            run, why = seen
            out.append((name, False, f"{name}: no green dispatch on {branch} at {head[:10]}; "
                                     f"newest read: run {run['databaseId']}: {why}"))
        else:
            out.append((name, False, f"{name}: no dispatched {wf} run on {branch}"))
    return out


def decide(sha, cwd, included, runs_of, jobs_of):
    """[(lane, ok, message)] over LANES."""
    out = []
    for name, wf, job in LANES:
        runs = runs_of(wf)
        newest = None   # the newest run read, when none stood for the commit
        red = None      # the newest run that stood for it and was not green
        hit = None
        for run in runs:  # newest first
            ok, why = relation(run["headSha"], sha, cwd, included)
            if not ok:
                newest = newest or (run, why)
                continue
            bar = dispatch_bar(run, sha, name, job, jobs_of)
            if bar:
                newest = newest or (run, bar)
                continue
            v = lane_verdict(run, job, jobs_of)
            if v == "success":
                hit = (run, why)
                break
            red = red or (run, f"{name} was `{v}` there ({why})")
        newest = red or newest
        if hit:
            run, why = hit
            kind = "dispatched" if run.get("event") == "workflow_dispatch" else "scheduled"
            out.append((name, True, f"{name}: green in {kind} run {run['databaseId']} on "
                                    f"{run['headSha'][:10]} ({why})"))
        elif newest:
            run, why = newest
            out.append((name, False, f"{name}: no green run on {sha[:10]} or a docs-only ancestor "
                                     f"in the last {len(runs)} scheduled or dispatched {wf} runs on main; newest read: "
                                     f"run {run['databaseId']} on {run['headSha'][:10]}: {why}"))
        else:
            out.append((name, False, f"{name}: no scheduled or dispatched {wf} run on main to read"))
    return out


def live(repo):
    cache = {}

    def runs_of(wf):
        if wf not in cache:
            runs = []
            for event in ("schedule", "workflow_dispatch"):
                runs += gh_json(["run", "list", "--repo", repo, "--workflow", wf, "--branch", "main",
                                 "--event", event, "--status", "completed", "--limit", str(LIMIT),
                                 "--json", "databaseId,conclusion,headSha,headBranch,event,createdAt"])
            cache[wf] = sorted(runs, key=lambda r: r.get("createdAt", ""), reverse=True)
        return cache[wf]

    bcache = {}

    def branch_runs_of(wf, branch):
        if (wf, branch) not in bcache:
            runs = gh_json(["run", "list", "--repo", repo, "--workflow", wf, "--branch", branch,
                            "--event", "workflow_dispatch", "--status", "completed",
                            "--limit", str(LIMIT),
                            "--json", "databaseId,conclusion,headSha,headBranch,event,createdAt"])
            bcache[(wf, branch)] = sorted(runs, key=lambda r: r.get("createdAt", ""), reverse=True)
        return bcache[(wf, branch)]

    jobs = {}

    def jobs_of(rid):
        if rid not in jobs:
            jobs[rid] = gh_json(["run", "view", str(rid), "--repo", repo, "--json", "jobs"])["jobs"]
        return jobs[rid]

    return runs_of, jobs_of, branch_runs_of


# ------------------------------------------------------------------ self-test

def self_test():
    env = nros_clear_inherited_git_env(dict(os.environ))
    env.update(GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
               GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_NOSYSTEM="1")
    saved = dict(os.environ)
    os.environ.clear()
    os.environ.update(env)
    fails = []
    try:
        with tempfile.TemporaryDirectory() as t:
            r = Path(t)

            def g(*a):
                p = git(list(a), r)
                if p.returncode != 0:
                    raise RuntimeError(p.stderr)
                return p.stdout.strip()

            g("init", "-q", "-b", "main")

            def commit(path, text):
                f = r / path
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_text(text)
                g("add", path)
                g("commit", "-q", "-m", path)
                return g("rev-parse", "HEAD")

            a = commit("packages/core/a.rs", "1")          # code: the lanes ran here
            b = commit("book/src/guide/a.md", "2")          # docs-only past a
            c = commit("packages/core/c.rs", "3")           # code past b
            g("checkout", "-q", "-b", "side", a)
            side = commit("packages/core/s.rs", "4")        # not an ancestor of b
            g("checkout", "-q", "main")
            read_by_rust = {"book/src/guide/a.md"}

            def run(i, head, concl="success", event="schedule", branch="main"):
                return {"databaseId": i, "headSha": head, "conclusion": concl, "createdAt": f"{i:04d}",
                        "event": event, "headBranch": branch}

            def disp(i, head, concl="success", branch="main"):
                return run(i, head, concl, "workflow_dispatch", branch)

            def scenario(nightly, matrix, jobs, daily):
                def runs_of(wf):
                    pick = {"nightly.yml": nightly, "run-matrix.yml": matrix}.get(wf)
                    if pick is None:
                        pick = daily.get(wf, [run(5, a)])
                    return sorted(pick, key=lambda x: x["createdAt"], reverse=True)
                return runs_of, lambda rid: jobs[rid]

            green = [{"name": "tier 1 (cells)", "conclusion": "success"},
                     {"name": "tier 2 (1-wise matrix)", "conclusion": "success"}]
            skip1 = [{"name": "tier 1 (cells)", "conclusion": "skipped"},
                     {"name": "tier 2 (1-wise matrix)", "conclusion": "success"}]
            red2 = [{"name": "tier 1 (cells)", "conclusion": "success"},
                    {"name": "tier 2 (1-wise matrix)", "conclusion": "failure"}]
            # The nros12 shape (run-matrix 47555005043): tier 1 and tier 2 and
            # their verdict jobs green, the pairwise job beside them red.
            pw_red = green + [{"name": "tier 1 — VERDICT: cells ran and passed", "conclusion": "success"},
                              {"name": "tier 2 — VERDICT: cells ran and passed", "conclusion": "success"},
                              {"name": "tier 2 nightly (pairwise cover)", "conclusion": "failure"}]
            verdict1_red = green + [{"name": "tier 1 — NO VERDICT: the job ended before it reported",
                                     "conclusion": "failure"}]

            def verdict(sha, nightly, matrix, jobs, included=frozenset(), daily=None):
                rs, js = scenario(nightly, matrix, jobs, daily or {})
                return {n: (ok, m) for n, ok, m in decide(sha, str(r), set(included), rs, js)}

            ALL = {"nightly", "tier 1", "tier 2", "host-tests", "live-peer"}
            none = {"host-tests.yml": [], "live-peer.yml": []}
            cases = [
                ("every lane green on the commit itself", a,
                 [run(1, a)], [run(2, a)], {2: green}, {}, set()),
                ("one docs-only commit past a green run", b,
                 [run(1, a)], [run(2, a)], {2: green}, {}, set()),
                ("no green nightly: the only nightly is red", b,
                 [run(1, a, "failure")], [run(2, a)], {2: green}, {}, {"nightly"}),
                ("no nightly that stands for the commit (a side branch)", b,
                 [run(1, side)], [run(2, a)], {2: green}, {}, {"nightly"}),
                ("red tier 2 is refused even with a green nightly", b,
                 [run(1, a)], [run(2, a)], {2: red2}, {}, {"tier 2"}),
                ("code changed since the green run", c,
                 [run(1, a)], [run(2, a)], {2: green}, {}, ALL),
                ("a book page Rust reads is not documentation", b,
                 [run(1, a)], [run(2, a)], {2: green}, read_by_rust, ALL),
                ("an older green run counts when the newest is red", b,
                 [run(3, b, "failure"), run(1, a)], [run(2, a)], {2: green}, {}, set()),
                ("no run at all", a, [], [], {}, {}, ALL, none),
                ("a red host-tests blocks with every other lane green", b,
                 [run(1, a)], [run(2, a)], {2: green}, {}, {"host-tests"},
                 {"host-tests.yml": [run(6, a, "failure")]}),
                ("a red live-peer blocks with every other lane green", b,
                 [run(1, a)], [run(2, a)], {2: green}, {}, {"live-peer"},
                 {"live-peer.yml": [run(6, a, "failure")]}),
                ("a green dispatch on main at the commit counts", a,
                 [disp(1, a)], [disp(2, a)], {1: [], 2: green, 5: [], 6: []}, {}, set(),
                 {"host-tests.yml": [disp(5, a)], "live-peer.yml": [disp(6, a)]}),
                ("a dispatch at a docs-only ancestor does not count", b,
                 [disp(1, a)], [run(2, a)], {1: [], 2: green}, {}, {"nightly"}),
                ("a dispatch on a branch does not count", a,
                 [disp(1, a, branch="fix/x")], [run(2, a)], {1: [], 2: green}, {}, {"nightly"}),
                ("a skipped job refuses its own lane, not the lane beside it", a,
                 [run(1, a)], [disp(2, a)], {2: skip1}, {}, {"tier 1"}),
                ("another lane's red job does not refuse a dispatch's green lanes", a,
                 [run(1, a)], [disp(2, a, "failure")], {2: pw_red}, {}, set()),
                ("a lane's own red verdict job refuses it", a,
                 [run(1, a)], [disp(2, a, "failure")], {2: verdict1_red}, {}, {"tier 1"}),
                ("a red dispatch does not hide an older green scheduled run", a,
                 [disp(3, a, "failure"), run(1, a)], [run(2, a)], {3: [], 2: green}, {}, set()),
                ("a cancelled dispatch whose every job passed counts", a,
                 [disp(1, a, "cancelled")], [disp(2, a, "cancelled")],
                 {1: [{"name": "j", "conclusion": "success"}], 2: green, 5: [], 6: []}, {}, set(),
                 {"host-tests.yml": [disp(5, a)], "live-peer.yml": [disp(6, a)]}),
                ("a cancelled job refuses its own lane only", a,
                 [run(1, a)], [disp(2, a, "cancelled")],
                 {2: [{"name": "tier 1 (cells)", "conclusion": "cancelled"},
                      {"name": "tier 2 (1-wise matrix)", "conclusion": "success"},
                      {"name": "board results", "conclusion": "cancelled"}]}, {},
                 {"tier 1"}),
                ("a cancelled whole-run dispatch with a cancelled job does not count", a,
                 [disp(1, a, "cancelled")], [run(2, a)],
                 {1: [{"name": "j", "conclusion": "cancelled"}], 2: green}, {}, {"nightly"}),
                ("a cancelled dispatch with no jobs does not count", a,
                 [disp(1, a, "cancelled")], [run(2, a)], {1: [], 2: green}, {}, {"nightly"}),
                ("a cancelled SCHEDULED whole-run lane with every job green counts", a,
                 [run(1, a, "cancelled")], [run(2, a)],
                 {1: [{"name": "j", "conclusion": "success"}], 2: green}, {}, set()),
            ]
            for name, sha, nightly, matrix, jobs, inc, want_refused, *daily in cases:
                v = verdict(sha, nightly, matrix, jobs, inc, daily[0] if daily else None)
                refused = {n for n, (ok, _) in v.items() if not ok}
                if refused != want_refused:
                    fails.append(f"{name}: want refused {sorted(want_refused)}, got {sorted(refused)}")
            v = verdict(b, [run(7, a, "failure")], [run(2, a)], {2: green})
            if "run 7" not in v["nightly"][1] or "`failure`" not in v["nightly"][1]:
                fails.append(f"a refusal does not name the run and its verdict: {v['nightly'][1]}")
            v = verdict(b, [run(9, side), run(8, a, "failure")], [run(2, a)], {2: green})
            if "run 8" not in v["nightly"][1]:
                fails.append(f"a refusal names a run that does not stand for the commit over a red one "
                             f"that does: {v['nightly'][1]}")
            v = verdict(c, [run(1, a)], [run(2, a)], {2: green})
            if "code changed since" not in v["nightly"][1]:
                fails.append(f"a refusal does not say code changed: {v['nightly'][1]}")

            # W4: the release measured on its branch, at its exact head.
            br, head, older = "release/nros12", "h" * 40, "o" * 40

            def bdisp(i, sha, concl="success", branch=br, event="workflow_dispatch"):
                return {"databaseId": i, "headSha": sha, "conclusion": concl, "createdAt": f"{i:04d}",
                        "event": event, "headBranch": branch}

            ok_jobs = [{"name": "j", "conclusion": "success"}]
            all_wfs = sorted({wf for _, wf, _ in LANES})

            def bverdict(runs, jobs):
                # Every run of the workflow, whatever its branch: `branch_decide`'s
                # own check is what must reject another branch's run.
                def branch_runs_of(wf, _branch):
                    return sorted(runs.get(wf, []), key=lambda x: x["createdAt"], reverse=True)
                return {n for n, ok, _ in branch_decide(br, head, branch_runs_of,
                                                        lambda rid: jobs.get(rid, ok_jobs + green)) if not ok}

            every = {wf: [bdisp(10 + i, head)] for i, wf in enumerate(all_wfs)}
            bcases = [
                ("W4: every lane dispatched green on the branch at its head", every, {}, set()),
                ("W4: a lane run at an older branch commit does not count",
                 {**every, "nightly.yml": [bdisp(10, older)]}, {}, {"nightly"}),
                ("W4: a red job refuses its own lane, not the one sharing the run",
                 every, {10 + all_wfs.index("run-matrix.yml"): red2}, {"tier 2"}),
                ("W4: the pairwise job's red refuses neither tier 1 nor tier 2",
                 every, {10 + all_wfs.index("run-matrix.yml"): pw_red}, set()),
                ("W4: a skipped own job refuses its lane",
                 every, {10 + all_wfs.index("run-matrix.yml"): skip1}, {"tier 1"}),
                ("W4: a lane whose job is absent from the run is refused",
                 every, {10 + all_wfs.index("run-matrix.yml"): green[1:]}, {"tier 1"}),
                ("W4: a cancel that left every job green counts",
                 {**every, "host-tests.yml": [bdisp(10 + all_wfs.index("host-tests.yml"), head,
                                                    "cancelled")]}, {}, set()),
                ("W4: a run on main at the same commit is not the branch's",
                 {**every, "live-peer.yml": [bdisp(10, head, branch="main")]}, {}, {"live-peer"}),
                ("W4: a scheduled run is not a dispatch",
                 {**every, "nightly.yml": [bdisp(10, head, event="schedule")]}, {}, {"nightly"}),
                ("W4: an older green run counts behind a newer red one",
                 {**every, "nightly.yml": [bdisp(30, head, "failure"), bdisp(10, head)]},
                 {30: [{"name": "j", "conclusion": "failure"}]}, set()),
            ]
            for name, runs, jobs, want_refused in bcases:
                got = bverdict(runs, jobs)
                if got != want_refused:
                    fails.append(f"{name}: want refused {sorted(want_refused)}, got {sorted(got)}")
        # coverage: synthetic workflow dirs, then the real tree
        with tempfile.TemporaryDirectory() as t:
            d = Path(t)
            (d / "lane.yml").write_text("name: lane\non:\n  schedule:\n    - cron: '0 3 * * *'\n")
            (d / "infra.yml").write_text("name: infra\non:\n  workflow_dispatch:\n  schedule:  # x\n"
                                         "    - cron: '*/15 * * * *'\n")
            (d / "pr.yml").write_text("name: pr\non:\n  pull_request:\njobs:\n  j:\n"
                                      "    schedule:\n")  # a `schedule:` outside `on:` is no trigger
            lanes = (("l", "lane.yml", None),)
            if coverage(d, lanes, {"infra.yml": "polls runners"}):
                fails.append(f"coverage refuses a covered set: {coverage(d, lanes, {'infra.yml': 'r'})}")
            got = coverage(d, lanes, {})
            if len(got) != 1 or "infra.yml" not in got[0]:
                fails.append(f"coverage misses an unlisted scheduled workflow: {got}")
            got = coverage(d, lanes, {"infra.yml": "r", "gone.yml": "r"})
            if len(got) != 1 or "stale" not in got[0]:
                fails.append(f"coverage misses a stale NOT_LANES entry: {got}")
            got = coverage(d, lanes, {"infra.yml": "r", "lane.yml": "r"})
            if not any("both" in x for x in got):
                fails.append(f"coverage misses a workflow in both tables: {got}")
            if coverage(d, lanes, {"infra.yml": " "}) == []:
                fails.append("coverage accepts a NOT_LANES entry with no reason")
        if WORKFLOWS.is_dir():
            fails += [f"this tree: {x}" for x in coverage(WORKFLOWS)]
    finally:
        os.environ.clear()
        os.environ.update(saved)
    # The release path's gh helper (issue 3102) has its own cases; they run
    # here, on this gate's normal path, with their retry lines captured.
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
        rc = gh_retry.self_test()
    if rc != 0:
        fails.append("gh_retry: " + buf.getvalue().strip().splitlines()[-1])
    for f in fails:
        print(f"release-lanes-green self-test FAIL: {f}", file=sys.stderr)
    if fails:
        return 1
    print("release-lanes-green self-test: OK (exact commit, docs-only descendant, red nightly, "
          "side branch, red tier 2, code since, Rust-read page, older green, no runs, red host-tests, "
          "red live-peer; gh 5xx retry; dispatch: at the commit, docs-only ancestor, branch, skipped own job, "
          "another lane's red, own verdict red, red over green; cancelled: all jobs green, a cancelled own "
          "job, whole-run cancel, no jobs, scheduled; W4 branch: at the head, older head, red own job, "
          "pairwise red, skipped own job, absent job, green cancel, main not branch, schedule, older green; coverage: covered, unlisted, stale, both, no reason, this tree)")
    return 0


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--repo")
    ap.add_argument("--sha", action="append", default=[])
    ap.add_argument("--shas-from", help="a file of commits, one per line")
    ap.add_argument("--branch", help="the ref being released (W4: a release/* branch is measured "
                                     "on itself at --head)")
    ap.add_argument("--head", help="the commit being released (with --branch)")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args(argv)
    rc = self_test()
    if a.self_test or rc != 0:
        if rc != 0 and not a.self_test:
            print("::error::release-lanes-green: its self-test fails, so it cannot vouch for "
                  "this commit; the release is refused")
        return rc
    want = list(a.sha)
    if a.shas_from:
        want += [x.strip() for x in Path(a.shas_from).read_text().splitlines() if x.strip()]
    if not a.repo or not want:
        ap.error("--repo and at least one --sha (or --shas-from) are required")
    nros_clear_inherited_git_env()
    cwd = os.getcwd()
    included = GATE_TIER.included_markdown()
    runs_of, jobs_of, branch_runs_of = live(a.repo)
    lanes = (runs_of, jobs_of)
    if a.branch and a.branch.startswith("release/") and a.head:
        head = git(["rev-parse", f"{a.head}^{{commit}}"], cwd).stdout.strip() or a.head
        try:
            rows = branch_decide(a.branch, head, branch_runs_of, jobs_of)
        except RuntimeError as e:
            print(f"::error::release-lanes-green: could not read the lanes ({e}); the release is refused")
            return 1
        print(f"== {a.branch} at {head[:10]} (RFC-0148 W4: the release measured on its branch)")
        for _, ok, msg in rows:
            print(("OK      " if ok else "note    ") + msg)
        if all(ok for _, ok, _ in rows):
            print(f"release-lanes-green: {a.branch} at {head[:10]} passed every slow lane on the "
                  "branch itself (RFC-0148 W4)")
            return 0
        print("release-lanes-green: the branch is not measured at its head on every lane; "
              "falling back to the commits it was cut and picked from (phase-567 W1)")
    refused = []
    for w in dict.fromkeys(want):
        sha = git(["rev-parse", f"{w}^{{commit}}"], cwd).stdout.strip() or w
        try:
            rows = decide(sha, cwd, included, *lanes)
        except RuntimeError as e:
            print(f"::error::release-lanes-green: could not read the lanes ({e}); the release is refused")
            return 1
        print(f"== {sha[:10]}")
        for _, ok, msg in rows:
            print(("OK      " if ok else "::error::REFUSED ") + msg)
        if not all(ok for _, ok, _ in rows):
            refused.append(sha[:10])
    if not refused:
        print("release-lanes-green: every commit passed every slow lane (phase-567 W1)")
        return 0
    print(f"release-lanes-green: refused {', '.join(refused)}: a release cuts only from commits every "
          f"slow lane ({', '.join(n for n, _, _ in LANES)}) passed, or docs-only descendants of "
          "them (phase-567 W1)")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
