#!/usr/bin/env python3
"""Which STAGE did a staged lane reach? — issue 1158, item 3.

## The defect

`run-matrix.yml` is the only automated path to tier 2's runtime cells. Its last
eight runs all say the same word — `failure` — and they hide FOUR different
stories:

    2026-09-01/02/03   died in `Verify this runner's labels are true`
    2026-09-04/05      died in `just setup tier2`
    2026-09-06 x3      died in `just build tier2`

Not one of them is a test result. Every failure is UPSTREAM of the cells, so the
lane produced no runtime verdict on any of those days — and a reader of the run
list cannot tell that from a reader of a run that ran its cells and found a real
regression. CLAUDE.md states the rule:

  > A red CI lane answers one of two questions and they look identical — the
  > lane RAN and the code is broken (a verdict), or it never ran (no verdict). A
  > uniformly-red lane has NO signal capacity.

This is the same shape issue 1043 fixed one layer down, for
`check-submodule-pins`: where there were two outcomes (OK / FAIL) there are
really three, and the third is "this could not be evaluated here". A lane needs
the same three:

    VERDICT     the cells RAN. Green or red, the answer is about the code.
    NO VERDICT  the lane stopped before the cells. The answer is about the lane.
    DID NOT RUN the job never started (interlock off, no runner).

## Why not a new mechanism

`nightly-triage.py` already classifies a failing job as verdict / no-verdict by
its failing STEP, and `queue-triage.sh` does the INFRA / MINE split for the
merge queue. This is the same question a third time, so it reuses their shape
and their hard-won lessons rather than inventing a fourth:

  * WORD BOUNDARIES, not substrings. `run` matches inside `runner`, which made
    `Verify this runner's labels are true` — the single most common failure in
    this very lane — score as a real failure. That is recorded in
    `nightly-triage.py`; repeating the mistake here would be a choice.
  * The FIRST failing step decides. Later steps fail because the first did.
  * It REPORTS, never gates. Exit status is always 0. A reporter that can redden
    a run has an opinion about the lane it was built to describe.

What is new here is the third axis nightly-triage does not have. Its question is
binary (was this failure a verdict?); this lane has an ORDERED pipeline —
provisioning -> build -> cells — and "how far did it get" is the thing a reader
needs. `just build tier2` failing is a real verdict about the code AND still not
the runtime verdict this lane exists to produce, and only a stage model can say
both of those at once.

## One classifier, two callers

`classify()` takes the same shape from both directions:

  * in the workflow, `steps.<id>.outcome` for each staged step (`--report`);
  * after the fact, `gh run view --json jobs` (`--history`).

Those two vocabularies are identical — `success` / `failure` / `skipped` /
`cancelled` — which is what makes the historical validation evidence about the
live path and not merely a related test. Every run in `HISTORICAL` below is a
real run of this lane, recorded from `gh`, and asserted in the self-test.

Usage::

    lane-stage.py --report --lane "tier 2 (1-wise matrix)"   # in-workflow
    lane-stage.py --history [--runs 8] [--workflow run-matrix.yml]
    lane-stage.py --selftest
"""

import argparse
import collections
import datetime
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(
    os.path.abspath(__file__))), "lib"))
import lane_step_markers  # noqa: E402  (issue 1754 — one parser, shared)
import repo_identity  # noqa: E402

REPO = repo_identity.api_slug("NROS_QUEUE_REPO")

# The lane's pipeline, in order. A stage is reached only by finishing the one
# before it, which is what makes "how far did it get" a single number.
PROVISIONING, BUILD, CELLS = "provisioning", "build", "cells"
STAGE_ORDER = (PROVISIONING, BUILD, CELLS)

# Step name -> stage. Matched with WORD BOUNDARIES against the lowercased name,
# most specific stage first, because a step that names the thing under test
# belongs to that stage even when it also prepares something.
#
# `run` is deliberately absent from every list: it is a substring of `runner`,
# and `Verify this runner's labels are true` is the most frequent failure in
# this lane. nightly-triage.py records what that cost there.
STAGE_MARKERS = (
    # The cells: the runtime verdict this lane exists to produce.
    (CELLS, ("ci", "matrix", "test", "e2e", "cell", "cells")),
    # The build: real code failures, but not the runtime verdict.
    (BUILD, ("build",)),
    # Everything that has to be true before the lane can build anything.
    # `ledger` is live-peer.yml's: that lane reads `.config/interop-verdicts.toml`
    # before it runs anything, and a lane that cannot read its own membership
    # has not reached a stage.
    #
    # `submodules` and `check out` are here beside their singular/closed
    # spellings because the matcher uses WORD BOUNDARIES: `\bsubmodule\b` does
    # not match "submodules", and `\bcheckout\b` does not match "check out".
    # A step named `Check out the submodules the fixtures vendor` therefore
    # matched NOTHING and fell out of every stage — silently, since an
    # unclassified step is simply not a stage. Caught by the self-test when the
    # step was added; the same boundary rule that keeps `run` out of `runner`
    # needs every inflection spelled.
    (PROVISIONING, ("setup", "set up", "provision", "install", "checkout",
                    "check out", "cache", "fetch", "submodule", "submodules",
                    "labels", "doctor", "ledger", "reclaim disk", "free disk",
                    "apt", "rustup", "register")),
)

# Steps that belong to no stage: housekeeping that runs `if: always()` after the
# lane has already decided. Counting these as a stage would let a successful
# `Sweep orphans and disk` claim the lane got somewhere.
NOT_A_STAGE = ("upload", "sweep", "complete job", "post ")

LABELS = {
    "verdict-pass": "VERDICT: cells ran and passed",
    "verdict-fail": "VERDICT: cells ran and FAILED",
    # issue 1671 in the lanes. A build that KEEPS GOING records the rows it
    # could not build and still fails its step, and the cells step then runs
    # for everything that did build. The cells' outcome alone would call a run
    # whose every built cell passed `cells ran and passed` while rows did not
    # build: green-looking text on a red lane.
    "verdict-build-rows": "VERDICT: cells ran, and fixture row(s) FAILED to build",
    # GitHub #5363/#5364. Every cell passed, and a lane step AFTER the cells
    # failed: `check::max-frame` in tier 2 (run 51595304123, "Real failures:
    # 0 / 0", then max-frame FAIL). The lane is red, so it stays a failing
    # verdict, but `cells ran and FAILED` sent weeks of triage to cells that
    # had passed. Worded so no reader matching `cells ran and passed` takes
    # it for green.
    "verdict-after-cells": "VERDICT: the cells passed; a step after them FAILED",
    "no-verdict-provisioning": "NO VERDICT: stopped in provisioning",
    "no-verdict-build": "NO VERDICT: stopped in the build",
    # phase-441 W4. The cells STEP ran and failed, and the runner it invoked
    # said the cells themselves did not produce results — a fixture that would
    # not build, a peer that is not installed, a membership that only skipped.
    # Without this, a step outcome is the whole story and every such run reads
    # as "a recorded-passing cell regressed", which is the one thing the
    # live-peer lane exists to say.
    "no-verdict-cells": "NO VERDICT: the cells could not run",
    # issue 1754. The cells STEP is `just ci <lane>`, and its first inner step
    # is the `check::default` preflight: run 37685900447 failed there (one
    # `check fast` gate), ran 0 cells, and read `cells ran and FAILED`. The
    # runner's own `<== … FAILED` marker on a non-cell step, with no cell step
    # started, is the positive evidence this label needs.
    "no-verdict-preflight": "NO VERDICT: preflight failed before any cell",
    # GitHub #7551. `just ci matrix` runs `_lane-gate`, the fixture-freshness
    # gate, BEFORE its step runner; run 51072657162 refused there (five
    # fixtures missing), started no cell, and read `cells ran and FAILED`.
    "no-verdict-lane-gate": "NO VERDICT: the lane's fixtures are missing or stale",
    # GitHub #7551. The cells step names a step record and the record holds no
    # `cells started` line and no named failure: the lane recipe stopped before
    # its runner marked anything (a router or workspace check ahead of it).
    "no-verdict-before-runner": "NO VERDICT: stopped before any lane step started",
    "no-verdict-none": "NO VERDICT: died before any stage",
    # issue 1790. The job COMPLETED while one of its steps was still
    # `in_progress`: the runner went away mid-step (stopped, crashed, lost its
    # network). Nothing inside the job reported — its own `if: always()`
    # reporter never ran — so the step is the only evidence of how far it got.
    "no-verdict-runner-lost": "NO VERDICT: runner lost mid-job",
    "cancelled": "NO VERDICT: cancelled",
    # issue 1365. A job GitHub cancelled with NO steps never had a runner:
    # `runner_name` is empty and `steps` is `[]`. Two causes look alike in
    # `gh run list`, and only the wait tells them apart. A superseding
    # workflow (post-submit, queue) cancels an older pending job within
    # minutes; that is ordinary. GitHub's own queue limit cancels a job no
    # runner claimed for 24 h; that is a lane with no runner, and the
    # reporter used to print `cancelled` and exit 0 over it.
    "unclaimed": "NO VERDICT: cancelled before any runner claimed it",
    "unclaimed-expired": "NO VERDICT: no runner claimed it, and GitHub expired the job",
    "running": "still running",
    "did-not-start": "DID NOT START",
}


def stage_of(step_name):
    """The stage a step belongs to, or None if it belongs to no stage."""
    # GitHub #7559: a `${{ ... }}` expression is not the step's words. The
    # merge lane's steps read `just build merge (${{ matrix.board }} shard)`,
    # and `matrix` is a CELLS marker, so the build step classified as cells.
    low = re.sub(r"\$\{\{.*?\}\}", " ", (step_name or "")).lower()
    if any(marker in low for marker in NOT_A_STAGE):
        return None
    for stage, markers in STAGE_MARKERS:
        for m in markers:
            if re.search(rf"\b{re.escape(m)}\b", low):
                return stage
    return None


Result = collections.namedtuple(
    "Result", "kind stage label failing_step reached_cells")


PREFLIGHT = "preflight"
LANE_GATE = "lane-gate"


def _after_the_cells(inner):
    """Whether the first inner step that FAILED is a non-cell step that started
    after a cell step: the cells finished without a failure (the runner stops
    at the first red step, so a failing cell would have been first), and a gate
    or measurement after them is what went red."""
    step = inner.failed_step
    if not step or step in lane_step_markers.CELL_STEPS or step not in inner.started:
        return False
    at = inner.started.index(step)
    return any(s in lane_step_markers.CELL_STEPS for s in inner.started[:at])


def classify(steps, job_conclusion=None, cells_ran=None, inner=None):
    """Classify one job's ordered steps.

    `steps` is [{"name": str, "conclusion": str}] — the shape `gh run view
    --json jobs` returns AND the shape the workflow reports from
    `steps.<id>.outcome`. `job_conclusion` is optional and only used to tell a
    job that died with no failing step from one that never ran.

    `cells_ran` is the FOURTH axis, and only the in-workflow half can supply it
    (phase-441 W4): a step outcome says the cells step failed, never whether the
    cells produced results. `just linux test-live-peer-regression` already
    knows — it answers 2 for "this lane could not run" and 1 for a real
    regression — and the workflow forwards that as `NROS_LANE_CELLS_RAN`.
    `None` means nobody said, which is what `--history` has for every past run,
    so the classification there is unchanged.

    `inner` is the FIFTH (issue 1754): a `lane_step_markers.Reached` read from
    the step runner's markers INSIDE the cells step. Its `cells_ran is False`
    means a non-cell inner step (the `check::default` preflight) reported
    FAILED before any cell started.

    A step's `status` is the SIXTH (issue 1790), and only `gh run view --json
    jobs` has it: a step still `in_progress` in a job that has a conclusion
    means the runner was lost in that step. The workflow's `steps.<id>.outcome`
    has no such state — when the runner is lost, the reporter never runs.

    Returns a Result whose `kind` is one of:
        verdict-pass  verdict-fail  no-verdict  cancelled  running
    """
    if job_conclusion in ("failure", "cancelled"):
        lost = next((s for s in steps if s.get("status") == "in_progress"), None)
        if lost is not None:
            return Result("no-verdict", stage_of(lost.get("name", "")),
                          LABELS["no-verdict-runner-lost"],
                          lost.get("name", ""), False)
    staged = [(s, stage_of(s.get("name", ""))) for s in steps]
    concl = {}
    for s, st in staged:
        if st is None:
            continue
        # First conclusion wins: a stage is decided by the step that decides it,
        # and a later `Post Run actions/checkout` must not overwrite it.
        concl.setdefault(st, s.get("conclusion"))

    failed = [s for s, st in staged if s.get("conclusion") == "failure"]
    first_failing = failed[0].get("name", "") if failed else ""

    cells = concl.get(CELLS)
    if cells == "success" and concl.get(BUILD) == "failure":
        return Result("verdict-fail", BUILD, LABELS["verdict-build-rows"],
                      first_failing, True)
    if cells == "success":
        return Result("verdict-pass", CELLS, LABELS["verdict-pass"], "", True)
    if cells == "failure":
        if cells_ran is False:
            return Result("no-verdict", CELLS, LABELS["no-verdict-cells"],
                          first_failing, False)
        if inner is not None and inner.cells_ran is False:
            if inner.failed_step == "_lane-gate":
                return Result("no-verdict", LANE_GATE,
                              LABELS["no-verdict-lane-gate"],
                              f"{first_failing} -> _lane-gate", False)
            if not inner.failed_step:
                return Result("no-verdict", PREFLIGHT,
                              LABELS["no-verdict-before-runner"],
                              first_failing, False)
            return Result("no-verdict", PREFLIGHT,
                          LABELS["no-verdict-preflight"],
                          f"{first_failing} -> {inner.failed_step}", False)
        if inner is not None and inner.cells_ran and _after_the_cells(inner):
            return Result("verdict-fail", CELLS, LABELS["verdict-after-cells"],
                          f"{first_failing} -> {inner.failed_step}", True)
        return Result("verdict-fail", CELLS, LABELS["verdict-fail"],
                      first_failing, True)

    # The cells did not run. How far DID it get? The stage that failed, or — if
    # nothing failed — the last stage that succeeded.
    if failed:
        stopped = stage_of(first_failing)
    else:
        reached = [st for st in STAGE_ORDER if concl.get(st) == "success"]
        stopped = reached[-1] if reached else None

    if job_conclusion == "cancelled" or any(
            s.get("conclusion") == "cancelled" for s, _ in staged):
        return Result("cancelled", stopped, LABELS["cancelled"],
                      first_failing, False)

    if not failed and job_conclusion not in ("failure", "success", None):
        return Result("running", stopped, LABELS["running"], "", False)

    key = {PROVISIONING: "no-verdict-provisioning",
           BUILD: "no-verdict-build"}.get(stopped, "no-verdict-none")
    return Result("no-verdict", stopped, LABELS[key], first_failing, False)


# --------------------------------------------------------------------------
# --report: the in-workflow half.
# --------------------------------------------------------------------------

def _read_step_record():
    """The step runner's markers from `$NROS_LANE_STEP_RECORD` (issue 1754).

    Unset is `None` — this lane keeps no record, the old classification holds.

    A NAMED record is positive-evidence-only (GitHub #7551): only a `cells
    started` line says cells ran. A record that is missing, empty, or ends
    without one is `cells_ran=False`, never "nobody said". The workflow deletes
    the record before the cells step, so its absence means the lane recipe
    stopped before its runner wrote anything — run 51072657162's `_lane-gate`
    refusal, which read `cells ran and FAILED` with no cell started.
    """
    path = os.environ.get("NROS_LANE_STEP_RECORD", "").strip()
    if not path:
        return None
    try:
        with open(path, encoding="utf-8") as fh:
            text = fh.read()
    except OSError:
        text = ""
    got = lane_step_markers.reached_cells(text)
    if got.cells_ran is None:
        return got._replace(cells_ran=False)
    return got


def _job_log_failed(job):
    """One job's failed-step log via `gh`, or '' — for `--history`."""
    jid = job.get("databaseId")
    if not jid:
        return ""
    try:
        out = subprocess.run(["gh", "run", "view", "--repo", REPO, "--job",
                              str(jid), "--log-failed"], capture_output=True,
                             text=True, timeout=180)
    except (OSError, subprocess.TimeoutExpired):
        return ""
    return out.stdout if out.returncode == 0 else ""


def report(lane, steps_json):
    try:
        steps = json.loads(steps_json)
    except (json.JSONDecodeError, TypeError) as exc:
        print(f"[WARN] lane-stage: NROS_LANE_STEPS unreadable ({exc}); "
              "reporting nothing", file=sys.stderr)
        return 0

    # A step that never ran reports an empty outcome, not `skipped`.
    steps = [{"name": s.get("name", "?"), "conclusion": s.get("conclusion") or "skipped"}
             for s in steps]
    # An UNSET variable is `None`, not False: "nobody said" and "the runner said
    # the cells did not run" are different answers, and only the second may turn
    # a red into a no-verdict.
    said = os.environ.get("NROS_LANE_CELLS_RAN", "").strip().lower()
    cells_ran = {"true": True, "false": False}.get(said)
    res = classify(steps, cells_ran=cells_ran, inner=_read_step_record())

    out = [f"{lane}: {res.label}"]
    if res.failing_step:
        out.append(f"  first failing step: {res.failing_step}")
    for s in steps:
        mark = {"success": "ok  ", "failure": "FAIL", "skipped": "----",
                "cancelled": "canc"}.get(s["conclusion"], "?   ")
        out.append(f"  [{mark}] {stage_of(s['name']) or '-':<12} {s['name']}")
    if not res.reached_cells:
        out.append("")
        out.append("  This run answers NOTHING about the code under test. The lane")
        out.append("  stopped before its cells, so a regression landing today would")
        out.append("  look exactly like this. On `run-matrix.yml` that is how issues")
        out.append("  1075/1098/1104/1114 rode in (issue 1158); this reporter exists")
        out.append("  so no lane has to learn it a second time.")
    print("\n".join(out))

    # An annotation, because it is the one thing visible on the run page and in
    # `gh run view` WITHOUT opening a log. `::notice` when the lane reported.
    level = "notice" if res.reached_cells else "warning"
    title = f"{lane}: {res.label}"
    detail = (f"first failing step: {res.failing_step}" if res.failing_step
              else "no step failed")
    print(f"::{level} title={title}::{detail}")

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as fh:
            fh.write(f"### {lane} — {res.label}\n\n")
            fh.write("| stage | step | outcome |\n| --- | --- | --- |\n")
            for s in steps:
                fh.write(f"| {stage_of(s['name']) or '—'} | `{s['name']}` "
                         f"| {s['conclusion']} |\n")
            fh.write("\n")
            if res.reached_cells:
                fh.write("The cells ran, so this run **is** a verdict about the "
                         "code.\n")
            else:
                fh.write("**The cells did not run**, so this run is not a verdict "
                         "about the code — it is a verdict about the lane. See "
                         "issue 1158.\n")

    gh_out = os.environ.get("GITHUB_OUTPUT")
    if gh_out:
        with open(gh_out, "a", encoding="utf-8") as fh:
            fh.write(f"stage={res.stage or 'none'}\n")
            fh.write(f"kind={res.kind}\n")
            fh.write(f"label={res.label}\n")
            fh.write(f"reached_cells={'true' if res.reached_cells else 'false'}\n")
    # ALWAYS 0. This describes the lane; the lane's own steps colour the run.
    return 0


# --------------------------------------------------------------------------
# --history: the run-list half.
# --------------------------------------------------------------------------

def gh_json(args):
    try:
        out = subprocess.run(["gh"] + args, capture_output=True, text=True,
                             timeout=180)
    except (OSError, subprocess.TimeoutExpired) as exc:
        print(f"[WARN] gh failed: {exc}", file=sys.stderr)
        return None
    if out.returncode != 0:
        print(f"[WARN] gh exited {out.returncode}: {out.stderr.strip()[:200]}",
              file=sys.stderr)
        return None
    try:
        return json.loads(out.stdout)
    except json.JSONDecodeError:
        return None


# issue 1365 — GitHub cancels a job that waited 24 h for a runner. Anything
# this long unclaimed is that expiry, not a supersede (those cancel within
# minutes of the newer run); the margin covers GitHub's own rounding.
UNCLAIMED_EXPIRY_S = 23 * 3600


def _iso_s(stamp):
    """Seconds since the epoch for one of GitHub's `...Z` timestamps, or None."""
    try:
        return datetime.datetime.strptime(
            stamp, "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=datetime.timezone.utc).timestamp()
    except (TypeError, ValueError):
        return None


def unclaimed_wait(j):
    """Seconds a job waited before GitHub cancelled it with NO runner, or None
    when the job is not that (it has steps, so a runner took it; or it was not
    cancelled; or its timestamps are missing). For a job no runner claimed,
    `startedAt` is the moment it was queued — measured on job 103881434950."""
    if j.get("conclusion") != "cancelled" or j.get("steps"):
        return None
    start, done = _iso_s(j.get("startedAt")), _iso_s(j.get("completedAt"))
    if start is None or done is None:
        return None
    return max(0, done - start)


def classify_job(j):
    """One job of `gh run view --json jobs`, classified — `--history` and
    `--job-label` share it, so the run list and the coverage job's name can
    never give two answers about one job."""
    waited = unclaimed_wait(j)
    if waited is not None:
        key = "unclaimed-expired" if waited >= UNCLAIMED_EXPIRY_S else "unclaimed"
        h, m = divmod(int(waited) // 60, 60)
        return Result("no-verdict", None, f"{LABELS[key]} (queued {h}h{m:02d}m)",
                      "", False)
    res = classify(j.get("steps", []), j.get("conclusion"))
    # issue 1754 — a red cells step is only a verdict if a cell RAN;
    # the runner's markers in the log say whether one did.
    if res.kind == "verdict-fail":
        res = classify(j.get("steps", []), j.get("conclusion"),
                       inner=lane_step_markers.reached_cells(
                           _job_log_failed(j)))
    return res


def job_label(job_name, run_id):
    """`--job-label`: the label for one job of one run, from GitHub's own step
    record, for a job whose in-job reporter never ran (issue 1790).

    Prints the label, or nothing when the job cannot be read or says nothing
    a stage model can add (an unstaged job that failed normally). The caller
    keeps its own answer then. Always exit 0.
    """
    data = gh_json(["run", "view", str(run_id), "--repo", REPO, "--json", "jobs"])
    jobs = [j for j in (data or {}).get("jobs", []) if j.get("name") == job_name]
    if not jobs:
        return 0
    j = jobs[0]
    staged = any(stage_of(s.get("name", "")) for s in j.get("steps", []))
    res = classify_job(j)
    if staged or res.label == LABELS["no-verdict-runner-lost"] \
            or unclaimed_wait(j) is not None:
        print(res.label)
    return 0


def history(workflow, want, lane_job=None):
    runs = gh_json(["run", "list", "--repo", REPO, "--workflow", workflow,
                    "--limit", str(want), "--json",
                    "databaseId,createdAt,event,status,conclusion,headBranch"])
    if runs is None:
        print(f"no runs readable for {workflow} (is `gh` authenticated?)")
        return 0
    if not runs:
        print(f"{workflow}: no runs")
        return 0

    print(f"== {workflow} — last {len(runs)} run(s) ==\n")
    kinds = collections.Counter()
    for run in runs:
        data = gh_json(["run", "view", str(run["databaseId"]), "--repo", REPO,
                        "--json", "jobs"])
        jobs = (data or {}).get("jobs", [])
        # The lane job is the one with a stage-bearing step; the coverage job
        # that reports on it has none.
        lane_jobs = [j for j in jobs
                     if (lane_job is None or j.get("name") == lane_job)
                     and any(stage_of(s.get("name", "")) for s in j.get("steps", []))]
        if not lane_jobs:
            res = Result("no-verdict", None, LABELS["did-not-start"], "", False)
        else:
            res = classify_job(lane_jobs[0])
        if run.get("status") != "completed" and not res.failing_step:
            res = res._replace(kind="running", label=LABELS["running"])
        kinds[res.kind] += 1
        # phase-567 W6 — a dispatch on a feature branch is that branch's state,
        # not main's: label it, so a sort of this list cannot read it as main.
        branch = run.get("headBranch") or "?"
        where = "" if branch == "main" else f"  [branch {branch}, not main]"
        print(f"  {run['databaseId']}  {run['createdAt'][:16].replace('T', ' ')}"
              f"  {run.get('event', '?'):<18} {(run.get('conclusion') or run.get('status') or '?'):<9}"
              f" {res.label}{where}")
        if res.failing_step:
            print(f"{'':>58}   at: {res.failing_step}")

    # phase-567 W6 — a red latest run names its suspects: the commits merged
    # since each red lane job's last green run (scripts/ci/lane_suspects.py).
    # The newest COMPLETED run ON MAIN: a red dispatch on a feature branch is
    # that branch's regression, and naming main's commits as its suspects
    # would route it to the wrong authors (it did, 2026-11-16).
    done = next((r for r in runs if r.get("conclusion") and r.get("headBranch") == "main"), None)
    if done and done.get("conclusion") == "failure":
        print()
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        import lane_suspects
        print("\n".join(lane_suspects.suspects(workflow, done["databaseId"],
                                                [lane_job] if lane_job else None)))
        # Issue #6418: the suspects look BACK (green..red); a fix merged after
        # the red's head is invisible to them. Ask what has merged since.
        print()
        print("\n".join(lane_suspects.staleness(done["databaseId"],
                                                 jobs=[lane_job] if lane_job else None)))

    verdicts = kinds["verdict-pass"] + kinds["verdict-fail"]
    total = sum(kinds.values())
    print()
    print(f"  {verdicts} of {total} run(s) reached the cells and produced a VERDICT.")
    print(f"  {kinds['no-verdict']} of {total} run(s) produced NO VERDICT — the lane "
          "stopped before its cells.")
    if verdicts == 0 and total:
        print()
        print("  This lane has no signal capacity right now. A regression landing")
        print("  today is indistinguishable from yesterday's infrastructure red —")
        print("  'still red' and 'newly red' look the same in the run list.")
        print("  See issue 1158.")
    return 0


# --------------------------------------------------------------------------
# The self-test, over real recorded runs.
# --------------------------------------------------------------------------

def _steps(*pairs):
    return [{"name": n, "conclusion": c} for n, c in pairs]


# Every entry is a REAL run of `run-matrix.yml`, recorded from
# `gh run view <id> --json jobs` on 2026-09-07. These are the eight runs issue
# 1158 tabulates. Housekeeping steps are kept verbatim so the classifier is
# exercised on the noise it will actually see.
_TAIL = (("Upload junit and logs", "success"),
         ("Sweep orphans and disk", "success"),
         ("Post Run actions/checkout@v4", "success"),
         ("Complete job", "success"))

_DOCTOR_DIED = _steps(
    ("Set up job", "success"),
    ("Run actions/checkout@v4", "success"),
    ("Verify this runner's labels are true", "failure"),
    ("just setup tier2", "skipped"),
    ("just ci matrix", "skipped"),
    *_TAIL)

_SETUP_DIED = _steps(
    ("Set up job", "success"),
    ("Run actions/checkout@v4", "success"),
    ("just setup tier2", "failure"),
    ("Verify this runner's labels are true", "skipped"),
    ("just build tier2", "skipped"),
    ("just ci matrix", "skipped"),
    *_TAIL)

_BUILD_DIED = _steps(
    ("Set up job", "success"),
    ("Run actions/checkout@v4", "success"),
    ("just setup tier2", "success"),
    ("Verify this runner's labels are true", "success"),
    ("just build tier2", "failure"),
    ("just ci matrix", "skipped"),
    *_TAIL)

HISTORICAL = (
    # (run id, date, recorded steps, expected kind, expected stage)
    (33477831186, "2026-09-01", _DOCTOR_DIED, "no-verdict", PROVISIONING),
    (33599360758, "2026-09-02", _DOCTOR_DIED, "no-verdict", PROVISIONING),
    (33723333691, "2026-09-03", _DOCTOR_DIED, "no-verdict", PROVISIONING),
    (33844476113, "2026-09-04", _SETUP_DIED, "no-verdict", PROVISIONING),
    (33949734179, "2026-09-05", _SETUP_DIED, "no-verdict", PROVISIONING),
    (34000628352, "2026-09-06", _BUILD_DIED, "no-verdict", BUILD),
    (34007251082, "2026-09-06", _BUILD_DIED, "no-verdict", BUILD),
    (34016427482, "2026-09-06", _BUILD_DIED, "no-verdict", BUILD),
)


# The one run `live-peer.yml` has had, recorded from
# `gh run view 34186427723 --json jobs` on 2026-09-09. Verbatim, housekeeping
# included, and under the step names that run actually used — which is why the
# fixture step here still says `cells`: this is the evidence for the rename, not
# a copy of the tree after it.
_LIVE_PEER_34186427723 = _steps(
    ("Set up job", "success"),
    ("Initialize containers", "success"),
    ("Run actions/checkout@v4", "success"),
    ("Build the nros CLI", "success"),
    ("Report what the ledger claims, before running anything", "success"),
    ("Build the fixtures those cells resolve", "failure"),
    ("Run the cells with a recorded PASS", "skipped"),
    ("Ledger after the run", "success"),
    ("Post Run actions/checkout@v4", "success"),
    ("Stop containers", "success"),
    ("Complete job", "success"))

# Run 34300486133 (2026-09-09), the first dispatch after PR #780 fixed the silent
# abort. It got ONE STEP FURTHER and stopped on an honest precondition — the
# cyclonedds submodule was never checked out — which is the failure the
# `Check out the submodules the fixtures vendor` step was added for. Recorded
# under the step names of that run, i.e. WITHOUT that step.
_LIVE_PEER_34300486133 = _steps(
    ("Build the nros CLI", "success"),
    ("Report what the ledger claims, before running anything", "success"),
    ("Build the fixtures those rows resolve", "failure"),
    ("Run the cells with a recorded PASS", "skipped"))

# The same run as the workflow now reports it: four steps, current names.
_LIVE_PEER_FIXTURES_DIED = _steps(
    ("Build the nros CLI", "success"),
    ("Report what the ledger claims, before running anything", "success"),
    ("Build the fixtures those rows resolve", "failure"),
    ("Run the cells with a recorded PASS", "skipped"))


REPO_ROOT = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def _workflow_path(basename):
    return os.path.join(REPO_ROOT, ".github", "workflows", basename)


# A staged lane, and the step->stage map it MUST produce. Asserted against the
# workflow itself, both directions — the map is AUTHORED (each workflow hands
# `--report` a copy of its own `- name:` lines), and an authored map drifts the
# moment a step is renamed, silently and in the safe-looking direction.
#
# `report_job` is the job whose NAME carries the answer, because a check-run
# name is the last piece of a run that is legible without opening a log.
LaneSpec = collections.namedtuple(
    "LaneSpec", "workflow job report_job expected_map")

LANES = (
    LaneSpec("run-matrix.yml", "matrix", "coverage", {
        # phase-489 W6 — the persistent tree is synced before setup.
        "Check out the persistent fixture tree at this commit": PROVISIONING,
        # phase-596 W4 (#5201) -- the lane's measured disk need, before setup.
        "Check free disk against this lane's measured need": PROVISIONING,
        "just setup tier2": PROVISIONING,
        "Verify this runner's labels are true": PROVISIONING,
        "just build tier2": BUILD,
        "just ci matrix": CELLS,
    }),
    # issues 1684/1685 — tier 1's cells, moved off host-tests to this runner.
    LaneSpec("run-matrix.yml", "tier1", "coverage-tier1", {
        # phase-489 W6 — the persistent tree is synced before setup.
        "Check out the persistent fixture tree at this commit": PROVISIONING,
        # phase-596 W4 (#5201) -- the lane's measured disk need, before setup.
        "Check free disk against this lane's measured need": PROVISIONING,
        "just setup tier1": PROVISIONING,
        "Verify this runner's labels are true": PROVISIONING,
        "just build tier1": BUILD,
        "just ci tier1 run": CELLS,
    }),
    # GitHub #7559 — the pairwise cover. Same runner, same preflights as tier
    # 2, and until the derived check below it had no row, so no reporter.
    LaneSpec("run-matrix.yml", "matrix-nightly", "coverage-matrix-nightly", {
        "Check out the persistent fixture tree at this commit": PROVISIONING,
        "Check free disk against this lane's measured need": PROVISIONING,
        "just setup tier2-nightly": PROVISIONING,
        "Verify this runner's labels are true": PROVISIONING,
        "just build tier2-nightly": BUILD,
        "just ci matrix-nightly": CELLS,
    }),
    # GitHub #7559 — `just ci merge` (and, dispatched with lane=tier1, `just ci
    # tier1 run`): the hosted MATRIX of shards. No report job: see
    # `_one_lane_consistency` on matrix jobs.
    # `Provision the sources the test workspace loads` is not reported: `test`
    # is a CELLS marker, and a failure there still reads as provisioning
    # (the last reported stage that succeeded).
    LaneSpec("merge-runtime.yml", "merge-runtime", None, {
        "Provision the declared system closure": PROVISIONING,
        "just setup ${{ matrix.board }}": PROVISIONING,
        "just build ${{ inputs.lane || 'merge' }} (${{ matrix.board }} shard)": BUILD,
        "just ci ${{ inputs.lane || 'merge' }} (${{ matrix.board }} shard)": CELLS,
    }),
    # GitHub #7559 — the merge lane's zephyr shard, on the self-hosted runner.
    LaneSpec("merge-runtime.yml", "merge-runtime-self-hosted",
             "coverage-merge-zephyr", {
        "Check out the persistent fixture tree at this commit": PROVISIONING,
        "Check free disk against this lane's measured need": PROVISIONING,
        "just setup zephyr": PROVISIONING,
        "Verify this runner's labels are true": PROVISIONING,
        "just build merge (zephyr shard)": BUILD,
        "just ci merge (zephyr shard)": CELLS,
    }),
    # phase-433 W5. This lane already told "the run did not happen" from "a cell
    # regressed" — but only INSIDE the cell loop, by exit code. Everything above
    # the loop was a flat `failure`, which is the same ambiguity one step
    # upstream of the guard.
    LaneSpec("live-peer.yml", "regression", "stage", {
        "Build the nros CLI": BUILD,
        "Report what the ledger claims, before running anything": PROVISIONING,
        "Reclaim disk before the fixtures": PROVISIONING,
        "Check out the submodules the fixtures vendor": PROVISIONING,
        "Provision the declared system closure (phase-413 W3)": PROVISIONING,
        "Build the XRCE Agent against the sourced ROS (issue 0741)": BUILD,
        "Build the fixtures those rows resolve": BUILD,
        "Run the cells with a recorded PASS": CELLS,
    }),
    # phase-441 W4 — the same lane's board half, split out because these rows
    # need a board SDK and an emulator the host container does not carry. It is
    # a SEPARATE LaneSpec rather than more steps in `regression` for the reason
    # the split exists at all: "the board rows could not be built" and "the
    # board rows regressed" have to be different sentences, and a stage label
    # is per JOB.
    LaneSpec("live-peer.yml", "board", "stage-board", {
        "Build the nros CLI": BUILD,
        "Register the baked Zephyr SDK for this HOME": PROVISIONING,
        "Reclaim disk before the SDK setup": PROVISIONING,
        "Unblock the rustup clippy-preview conflict": PROVISIONING,
        "Provision the declared system closure (phase-413 W3)": PROVISIONING,
        "just setup the scopes those rows need": PROVISIONING,
        "Install clang + libclang for bindgen": PROVISIONING,
        "Build the fixtures those rows resolve": BUILD,
        "Provision cargo-nextest": PROVISIONING,
        "Run the board cells with a recorded PASS": CELLS,
    }),
    # Issue 1758 — the board rows the Zephyr image cannot build, in their own
    # job in the `nano-ros-ci` image, so each image's rows have their own stage.
    LaneSpec("live-peer.yml", "board-ci", "stage-board-ci", {
        "Build the nros CLI": BUILD,
        "Reclaim disk before the SDK setup": PROVISIONING,
        "Provision the declared system closure (phase-413 W3)": PROVISIONING,
        "just setup the scopes those rows need": PROVISIONING,
        "Build the fixtures those rows resolve": BUILD,
        "Provision cargo-nextest": PROVISIONING,
        "Run the board cells with a recorded PASS": CELLS,
    }),
)

# GitHub #7559 — WHICH JOBS ARE STAGED LANES is DERIVED, never authored.
#
# LANES above names the jobs whose wiring is checked, and for a year it was the
# only list: `matrix-nightly` (run-matrix.yml) and both `merge-runtime.yml`
# jobs run `just ci <lane>` through the same step runner as tier 2, with a
# preflight ahead of their cells, and none had a row — so none had a step
# record or a stage reporter, and every one of their reds read as "cells ran".
# A table can only be as complete as whoever wrote it; this asks the tree.
#
# A STAGED LANE is a `just/ci.just` recipe that runs `run-lane-steps.sh` with a
# cell step (`lane_step_markers.CELL_STEPS`) in its `steps=(...)`, directly or
# through a `just ci::<recipe>` it calls. A STAGED JOB is a workflow job with a
# step whose `run` says `just ci <staged lane>`. Every staged job needs a LaneSpec
# row, and every LaneSpec row must name a job that exists.

# `name params...: deps`. Params may carry defaults (`depth="run"`), so only
# `:=` (an assignment) is excluded, not every `=`.
_RECIPE_HEAD = re.compile(r"^([A-Za-z_][\w-]*)(?:\s[^:]*)?:(?!=)")
_CALLS = re.compile(r"\bjust\s+ci::([A-Za-z_][\w-]*)")
_STEPS = re.compile(r"\bsteps=\(([^)]*)\)")
# In COMMAND position only: a line's first word, after `;`/`&&`/`||`/`then`,
# or after a wrapper's `--` (`disk-balloon.sh run -- just ci merge`). A
# `just ci tier1 run` quoted inside a string is prose, not a lane run
# (nightly.yml's `lane-coverage` table has one).
_JUST_CI = re.compile(
    r"(?:^|[;&|]\s*|\bthen\s+|\s--\s+)just\s+ci\s+([A-Za-z0-9][\w-]*)",
    re.MULTILINE)


def _ci_recipes(text):
    """{recipe name: body text} for a justfile module's top-level recipes."""
    recipes, name, body = {}, None, []
    for line in text.splitlines():
        m = _RECIPE_HEAD.match(line)
        if m and not line.startswith((" ", "\t")):
            if name:
                recipes[name] = "\n".join(body)
            name, body = m.group(1), []
            continue
        if name and (line.startswith((" ", "\t")) or not line.strip()):
            body.append(line)
        elif name:
            recipes[name] = "\n".join(body)
            name, body = None, []
    if name:
        recipes[name] = "\n".join(body)
    return recipes


def staged_ci_lanes(ci_just_text):
    """The `just ci <lane>` names whose run reaches a cell step through the
    step runner (see the block comment above)."""
    recipes = _ci_recipes(ci_just_text)

    def direct(body):
        if "run-lane-steps.sh" not in body:
            return False
        return any(set(m.group(1).split()) & lane_step_markers.CELL_STEPS
                   for m in _STEPS.finditer(body))

    staged = {n for n, b in recipes.items() if direct(b)}
    grew = True
    while grew:
        grew = False
        for n, b in recipes.items():
            if n not in staged and any(c in staged for c in _CALLS.findall(b)):
                staged.add(n)
                grew = True
    return {n for n in staged if not n.startswith("_")}


def staged_jobs(workflows, lanes):
    """{(workflow basename, job id)} whose steps run `just ci <staged lane>`.

    `workflows` is {basename: parsed YAML}."""
    out = set()
    for fn, doc in workflows.items():
        for job_id, job in ((doc or {}).get("jobs") or {}).items():
            for step in (job or {}).get("steps") or []:
                run = "\n".join(l.strip()
                                for l in str(step.get("run", "")).splitlines())
                if any(lane in lanes for lane in _JUST_CI.findall(run)):
                    out.add((fn, job_id))
                    break
    return out


def _derived_lane_coverage(chk, lanes_table=None, ci_text=None, workflows=None):
    """Every staged job has a LaneSpec row; every row's job exists.

    The arguments are for the self-test's synthetic tree; unset reads the repo.
    """
    lanes_table = LANES if lanes_table is None else lanes_table
    if ci_text is None:
        try:
            with open(os.path.join(REPO_ROOT, "just", "ci.just"),
                      encoding="utf-8") as fh:
                ci_text = fh.read()
        except OSError:
            return ["[skip] lane-stage: just/ci.just unreadable — the derived "
                    "lane coverage arm did NOT run"]
    if workflows is None:
        try:
            import yaml
        except ModuleNotFoundError:
            return ["[skip] lane-stage: PyYAML missing — the derived lane "
                    "coverage arm did NOT run"]
        wf_dir = os.path.join(REPO_ROOT, ".github", "workflows")
        workflows = {}
        for fn in sorted(os.listdir(wf_dir)):
            if fn.endswith((".yml", ".yaml")):
                with open(os.path.join(wf_dir, fn), encoding="utf-8") as fh:
                    workflows[fn] = yaml.safe_load(fh)
    lanes = staged_ci_lanes(ci_text)
    chk("just/ci.just has staged lanes to derive from (a parser that finds "
        "none checks nothing)", bool(lanes))
    jobs = staged_jobs(workflows, lanes)
    rows = {(l.workflow, l.job) for l in lanes_table}
    for fn, job in sorted(jobs - rows):
        chk(f"{fn}: job `{job}` runs a staged `just ci` lane, so it needs a "
            "LaneSpec row (step record, stage reporter, stage in a job name)",
            False)
    chk(f"every job that runs a staged lane ({len(jobs)}) has a LaneSpec row",
        jobs <= rows)
    for fn, job in sorted(rows):
        doc = workflows.get(fn) or {}
        chk(f"LaneSpec `{fn}`/`{job}` names a job that exists",
            job in (doc.get("jobs") or {}))
    return []


_SYNTHETIC_CI_JUST = """\
lane-a:
    #!/usr/bin/env bash
    just ci::_lane-a-run
_lane-a-run:
    steps=(check::default test-all)
    bash scripts/ci/run-lane-steps.sh a "${steps[@]}"
gate:
    steps=(check::fast)
    bash scripts/ci/run-lane-steps.sh gate "${steps[@]}"
_helper := "not a recipe"
lane-x depth="run":
    steps=(check::cli-fresh test-ignored)
    bash scripts/ci/run-lane-steps.sh x "${steps[@]}"
"""

_SYNTHETIC_WORKFLOWS = {
    "w.yml": {"jobs": {
        "a": {"steps": [{"run": "source ./activate.sh\njust ci lane-a"}]},
        "g": {"steps": [{"run": "just ci gate"}]},
        "prose": {"steps": [{"run": 'echo "lane a is just ci lane-a"'}]},
        "x": {"steps": [{"run": "if true; then\n  wrap.sh run -- just ci lane-x\nfi"}]},
    }},
}


def _derived_lane_selftest(chk):
    lanes = staged_ci_lanes(_SYNTHETIC_CI_JUST)
    chk("derived lanes: a lane reached through `just ci::` and one with a "
        "defaulted param are staged; a runner with no cell step is not",
        lanes == {"lane-a", "lane-x"})
    jobs = staged_jobs(_SYNTHETIC_WORKFLOWS, lanes)
    chk("derived jobs: command position only, through a wrapper's `--` too; "
        "a quoted mention is not a run",
        jobs == {("w.yml", "a"), ("w.yml", "x")})
    verdicts = []

    def collect(desc, cond):
        verdicts.append((desc, cond))

    one_row = (LaneSpec("w.yml", "a", "report-a", {}),)
    _derived_lane_coverage(collect, one_row, _SYNTHETIC_CI_JUST,
                           _SYNTHETIC_WORKFLOWS)
    missing = [d for d, c in verdicts if not c]
    chk("negative control: a staged job with no LaneSpec row is refused, "
        "by name", any("job `x`" in d for d in missing))
    verdicts.clear()
    rows = one_row + (LaneSpec("w.yml", "x", "report-x", {}),
                      LaneSpec("w.yml", "gone", "report-gone", {}))
    _derived_lane_coverage(collect, rows, _SYNTHETIC_CI_JUST,
                           _SYNTHETIC_WORKFLOWS)
    missing = [d for d, c in verdicts if not c]
    chk("negative control: a LaneSpec row naming a job that is gone is refused",
        missing == ["LaneSpec `w.yml`/`gone` names a job that exists"])


# Kept for `--history`'s default and for anything importing the old name.
WORKFLOW = _workflow_path("run-matrix.yml")
EXPECTED_MAP = LANES[0].expected_map



def _lost_runner_reach(chk):
    """issue 1790 — every place a lane's absence of a label is turned into
    words must say which absence it is.

    1. A `'DID NOT START'` in a workflow is guarded by `result == 'skipped'`:
       a job that started and lost its runner leaves no label either.
    2. Every `report-interlock-coverage.sh` caller names a job that EXISTS in
       its workflow (the lookup is by name) and grants the token it needs.
    """
    try:
        import yaml
    except ModuleNotFoundError:
        return ["[skip] lane-stage: PyYAML missing — the lost-runner reach "
                "arm did NOT run"]
    wf_dir = os.path.join(REPO_ROOT, ".github", "workflows")
    if not os.path.isdir(wf_dir):
        return [f"[skip] lane-stage: {wf_dir} absent — lost-runner reach arm "
                "did NOT run"]
    bare, callers = [], 0
    for fn in sorted(os.listdir(wf_dir)):
        if not fn.endswith((".yml", ".yaml")):
            continue
        path = os.path.join(wf_dir, fn)
        with open(path, encoding="utf-8") as fh:
            text = fh.read()
        for n, line in enumerate(text.splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            for m in re.finditer(r"'DID NOT START'|:-DID NOT START", line):
                if not re.search(r"result == 'skipped' && $", line[:m.start()]):
                    bare.append(f"{fn}:{n}")
        doc = yaml.safe_load(text)
        jobs = doc.get("jobs", {}) or {}
        names = {j.get("name", k) for k, j in jobs.items()}
        for k, job in jobs.items():
            for st in job.get("steps", []) or []:
                run = str(st.get("run", ""))
                for lane in re.findall(
                        r'report-interlock-coverage\.sh\s*\\?\s*"([^"]+)"', run):
                    callers += 1
                    chk(f"{fn}: coverage lane `{lane}` names a job in its workflow",
                        lane in names)
                    chk(f"{fn}: job `{k}` can read the gated job's steps",
                        (job.get("permissions") or {}).get("actions") == "read"
                        and "GH_TOKEN" in (st.get("env") or {}))
    chk("every `DID NOT START` fallback is guarded by `result == 'skipped'` "
        f"(bare: {', '.join(bare) or 'none'})", not bare)
    chk("the reach arm found the coverage callers it polices", callers >= 4)
    return []


def _workflow_consistency(chk):
    """Cross-check every lane's authored step->stage map against its workflow.

    Returns lines to print when a check could not be made — a REPORTED skip,
    never a silent one (issue 1043's shape: "could not evaluate" is a third
    answer, not a pass).
    """
    try:
        import yaml
    except ModuleNotFoundError:
        return ["[skip] lane-stage: PyYAML missing — the workflow "
                "consistency arm did NOT run for ANY lane"]

    notes = []
    for lane in LANES:
        path = _workflow_path(lane.workflow)
        if not os.path.exists(path):
            notes.append(f"[skip] lane-stage: {path} absent — the consistency "
                         f"arm did NOT run for {lane.workflow}")
            continue
        with open(path, encoding="utf-8") as fh:
            doc = yaml.safe_load(fh)
        notes.extend(_one_lane_consistency(chk, lane, doc))
    return notes


REPORT_ACTION = "./.github/actions/report-lane-stage"
# The composite's input for each env variable the bare reporter step set.
_REPORT_INPUTS = {
    "NROS_LANE_STEPS": "steps",
    "NROS_LANE_STEP_RECORD": "step-record",
    "NROS_LANE_CELLS_RAN": "cells-ran",
}


def _reporter_field(step, env_name):
    """One reporter value, from a bare step's `env:` or the composite's `with:`."""
    if str(step.get("uses", "")) == REPORT_ACTION:
        return (step.get("with") or {}).get(_REPORT_INPUTS[env_name])
    return (step.get("env") or {}).get(env_name)


def _one_lane_consistency(chk, lane, doc):
    w = lane.workflow
    job = doc["jobs"][lane.job]
    steps = job["steps"]
    names = [s.get("name", "") for s in steps]
    # `--report` as well as the filename: a step that merely NAMES this script
    # is not this script's reporter, and one does — the board lane's setup step
    # tells the reader to add a scope here. Matching on the filename alone found
    # it, called the job's reporter ambiguous, and then died on the env of the
    # wrong step.
    #
    # The composite `.github/actions/report-lane-stage` IS this reporter, with
    # the env moved to `with:` inputs (`_reporter_field` reads either form).
    reporter = [
        s for s in steps
        if ("lane-stage.py" in str(s.get("run", ""))
            and "--report" in str(s.get("run", "")))
        or str(s.get("uses", "")) == REPORT_ACTION
    ]

    chk(f"{w} has exactly one lane-stage reporter", len(reporter) == 1)
    if not reporter:
        return []

    # Only a CONCLUSION's expression is replaced: a step NAME may carry one
    # (`just ci ${{ inputs.lane || 'merge' }} (${{ matrix.board }} shard)`,
    # GitHub #7559), and it must match the workflow's `- name:` verbatim.
    declared = json.loads(
        re.sub(r'("conclusion":\s*")\$\{\{[^}]*\}\}', r"\1success",
               _reporter_field(reporter[0], "NROS_LANE_STEPS") or "[]"))
    declared_names = [d["name"] for d in declared]

    chk(f"{w}: every reported step name is a real step in `{lane.job}`",
        all(n in names for n in declared_names))
    chk(f"{w}: every staged step is reported",
        set(declared_names) == set(lane.expected_map))
    for n in declared_names:
        chk(f"{w}: `{n}` still classifies as {lane.expected_map.get(n)}",
            stage_of(n) == lane.expected_map.get(n))
    # issue 1754 — a cells step that is a `just ci <lane>` runs a preflight
    # first, so its outcome alone cannot say a cell ran. It must hand the
    # runner a record, and the reporter must read the same one.
    cells_steps = [s for s in steps
                   if lane.expected_map.get(s.get("name", "")) == CELLS]
    for cs in cells_steps:
        if re.search(r"\bjust ci\b", str(cs.get("run", ""))):
            mine = (cs.get("env") or {}).get("NROS_LANE_STEP_RECORD")
            chk(f"{w}: `{cs['name']}` sets NROS_LANE_STEP_RECORD in its env",
                bool(mine))
            chk(f"{w}: the `{lane.job}` reporter reads the SAME record",
                bool(mine) and mine ==
                _reporter_field(reporter[0], "NROS_LANE_STEP_RECORD"))
    chk(f"{w}: the reporter runs `if: always()` — a stage report that is "
        "skipped when the lane dies is no report",
        "always()" in str(reporter[0].get("if", "")))
    if lane.report_job is None:
        # A MATRIX job (GitHub #7559, `merge-runtime`): one output per job, so
        # no single label can name every leg. Each leg's reporter still writes
        # its annotation and step summary; the row says so by having no
        # report job, rather than by pointing at one that reports nothing.
        chk(f"{w}: `{lane.job}` has no report job only because it is a "
            "matrix job", bool((job.get("strategy") or {}).get("matrix")))
        return []
    chk(f"{w}: `{lane.job}` exports the stage label for the report job's name",
        "stage.outputs.label" in
        str(job.get("outputs", {}).get("stage_label", "")))
    chk(f"{w}: the `{lane.report_job}` job's NAME carries the stage",
        f"needs.{lane.job}.outputs.stage_label" in
        str(doc["jobs"][lane.report_job]["name"]))
    chk(f"{w}: the `{lane.report_job}` job runs `if: always()`, so it reports "
        "on a dead run too",
        "always()" in str(doc["jobs"][lane.report_job].get("if", "")))
    return []


# issue 1754 — the two marker lines that matter, verbatim from run
# 37685900447's job log (GitHub's job/step/timestamp prefix included, because
# that is what `--history` and nightly-triage parse).
RUN_37685900447_LOG = (
    "tier 2 (1-wise matrix)\tUNKNOWN STEP\t2026-10-07T21:51:44.2448718Z "
    "==> ci tier2 [1/4] check::default — started 21:51:44Z\n"
    "tier 2 (1-wise matrix)\tUNKNOWN STEP\t2026-10-07T21:53:57.0939106Z "
    "check-zephyr-workspace-foreign-checkout: FAILED (issue 1387)\n"
    "tier 2 (1-wise matrix)\tUNKNOWN STEP\t2026-10-07T21:53:57.1090374Z "
    "<== ci tier2 [1/4] check::default — FAILED after 2m13s (at 21:53:57Z)\n"
    "tier 2 (1-wise matrix)\tUNKNOWN STEP\t2026-10-07T21:53:57.1103136Z "
    "ci tier2 FAILED at step 1 of 4 (check::default).\n")


def _read_or_empty(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return fh.read()
    except OSError:
        return ""


def _lane_gate_refusal(chk):
    """GitHub #7551 — a refusal before the step runner is never a VERDICT.

    Run 51072657162, job `tier 2 (1-wise matrix)`, 2026-12-22: `just build
    tier2` failed on one compile-check row, `just ci matrix` then refused in
    `_matrix-run` -> `_lane-gate` ("5 compile-check fixture(s) are missing or
    stale") before `run-lane-steps.sh` wrote a marker, and the report job read
    `VERDICT: cells ran and FAILED`. The log's own words: "no junit written by
    this run: the cells never started".

    The marker is produced by running the REAL `lane-refused.sh`, so the
    emitter and `lane_step_markers` stay one contract.
    """
    import tempfile
    run_51072657162 = _steps(
        ("just setup tier2", "success"),
        ("Verify this runner's labels are true", "success"),
        ("just build tier2", "failure"),
        ("just ci matrix", "failure"))
    chk("51072657162 without a record is what it USED to say (the defect)",
        classify(run_51072657162, "failure").kind == "verdict-fail")
    saved = os.environ.get("NROS_LANE_STEP_RECORD")
    try:
        with tempfile.TemporaryDirectory() as tmp:
            record = os.path.join(tmp, "lane-steps-tier2")
            os.environ["NROS_LANE_STEP_RECORD"] = record

            # The workflow deletes the record before the cells step; nothing
            # wrote one, so nothing says a cell ran.
            got = classify(run_51072657162, "failure", inner=_read_step_record())
            chk("a named record that was never written is NOT a verdict",
                got.kind == "no-verdict" and got.reached_cells is False
                and got.label != LABELS["verdict-fail"])
            chk("...and says the lane stopped before any lane step",
                got.label == LABELS["no-verdict-before-runner"])

            emitter = os.path.join(REPO_ROOT, "scripts", "ci", "lane-refused.sh")
            out = subprocess.run(["bash", emitter, "tier2", "_lane-gate"],
                                 env=dict(os.environ), capture_output=True,
                                 text=True)
            chk("lane-refused.sh exits 0 (it reports; the caller fails)",
                out.returncode == 0)
            chk("lane-refused.sh prints the line it records",
                out.stdout.strip() == _read_or_empty(record).strip() != "")
            got = classify(run_51072657162, "failure", inner=_read_step_record())
            chk("51072657162 with the `_lane-gate` marker reads as its own stage",
                got.kind == "no-verdict" and got.stage == LANE_GATE
                and got.label == LABELS["no-verdict-lane-gate"]
                and got.failing_step.endswith("_lane-gate"))
            chk("...and the same line in a job log reads the same (`--history`)",
                lane_step_markers.reached_cells(
                    "tier 2 (1-wise matrix)\tUNKNOWN STEP\t2026-12-22T17:40:00Z "
                    + out.stdout).failed_step == "_lane-gate")

            # A runner that started a step and was killed before it ended
            # leaves a record with no `cells started` line: still no verdict.
            with open(record, "w", encoding="utf-8") as fh:
                fh.write("==> ci tier2 [1/6] check::cli-fresh — started "
                         "06:00:00Z (cells marked)\n")
            got = classify(run_51072657162, "failure", inner=_read_step_record())
            chk("a named record that never says `cells started` is NOT a verdict",
                got.kind == "no-verdict")

            # Positive control: the record says the cells started, and the
            # cells step failed — that IS a verdict.
            with open(record, "a", encoding="utf-8") as fh:
                fh.write("<== ci tier2 [1/6] check::cli-fresh — ok after 1s "
                         "(at 06:00:01Z)\n"
                         "==> ci tier2 [2/6] test-all — started 06:00:01Z "
                         "(cells marked)\n"
                         "=== ci tier2 [2/6] test-all — cells started 06:00:02Z\n"
                         "<== ci tier2 [2/6] test-all — FAILED after 40m00s "
                         "(at 06:40:02Z)\n")
            got = classify(run_51072657162, "failure", inner=_read_step_record())
            chk("a record whose cells started and failed is still a VERDICT",
                got.kind == "verdict-fail" and got.reached_cells is True)
    finally:
        if saved is None:
            os.environ.pop("NROS_LANE_STEP_RECORD", None)
        else:
            os.environ["NROS_LANE_STEP_RECORD"] = saved


def _runner_marker_contract(chk):
    """Run the REAL `run-lane-steps.sh` against a stub `just` (issue 1754).

    The runner's marker format and `lane_step_markers` are one contract; a
    reworded marker would make every lane read `None` (nobody said) and the
    mislabel would return silently. So the producer is executed, not quoted.
    """
    import shutil
    import tempfile
    runner = os.path.join(REPO_ROOT, "scripts", "ci", "run-lane-steps.sh")
    if not shutil.which("bash") or not os.path.exists(runner):
        return ["[skip] lane-stage: bash or run-lane-steps.sh absent — the "
                "runner-marker contract arm did NOT run"]
    with tempfile.TemporaryDirectory() as tmp:
        stub = os.path.join(tmp, "just")
        marker = os.path.join(REPO_ROOT, "scripts", "ci", "lane-cells-started.sh")
        with open(stub, "w", encoding="utf-8") as fh:
            # The preflight fails; a cell step prints its `cells started` line
            # the way the real recipe does (#5258) and succeeds. With
            # STUB_CELL_PREFLIGHT=fail the cell step fails in its OWN
            # preconditions instead, before that line.
            fh.write('#!/bin/sh\ncase "$1" in check::*) exit 1;; esac\n'
                     'case "$1" in test-all)\n'
                     '  [ "${STUB_CELL_PREFLIGHT:-}" = fail ] && exit 1\n'
                     f'  bash "{marker}";;\nesac\nexit 0\n')
        os.chmod(stub, 0o755)
        record = os.path.join(tmp, "record")
        env = dict(os.environ, PATH=tmp + os.pathsep + os.environ.get("PATH", ""),
                   NROS_LANE_STEP_RECORD=record)
        rc = subprocess.run(["bash", runner, "tier2", "check::default",
                             "test-all"], env=env, capture_output=True,
                            text=True).returncode
        got = lane_step_markers.reached_cells(_read_or_empty(record))
        chk("run-lane-steps.sh: a failed preflight exits non-zero", rc != 0)
        chk("run-lane-steps.sh's RECORD says the preflight failed and no cell "
            "started", got.cells_ran is False
            and got.failed_step == "check::default")
        if os.path.exists(record):
            os.remove(record)
        subprocess.run(["bash", runner, "tier2", "rust-rtos-link-check",
                        "test-all"], env=env, capture_output=True)
        got = lane_step_markers.reached_cells(_read_or_empty(record))
        chk("run-lane-steps.sh's RECORD says a cell started", got.cells_ran is True)
        # #5258: run 46824423191's shape. `test-all` started and failed in its
        # own `_require-fixtures` precondition, before any cell.
        os.remove(record)
        subprocess.run(["bash", runner, "tier2", "rust-rtos-link-check", "test-all"],
                       env=dict(env, STUB_CELL_PREFLIGHT="fail"), capture_output=True)
        got = lane_step_markers.reached_cells(_read_or_empty(record))
        chk("#5258: a cell step that fails in its own preconditions ran NO cell",
            got.cells_ran is False and got.failed_step == "test-all")

        # A MEASUREMENT step runs after a red; an ordinary one after it does
        # not, and the lane still fails at its FIRST red. The stub answers
        # `just --dump` with one recipe marked `lane-step measurement`.
        dump = json.dumps({"recipes": {"measure-x": {"attributes": [
            {"metadata": ["lane-step", "measurement", "why"]}]}}, "modules": {}})
        stub2 = os.path.join(tmp, "m", "just")
        os.makedirs(os.path.dirname(stub2))
        with open(stub2, "w", encoding="utf-8") as fh:
            fh.write("#!/bin/sh\n"
                     f"[ \"$1\" = --dump ] && {{ printf '%s' '{dump}'; exit 0; }}\n"
                     'case "$1" in red-x) exit 1;; esac\nexit 0\n')
        os.chmod(stub2, 0o755)
        os.remove(record)
        env2 = dict(env, PATH=os.path.dirname(stub2) + os.pathsep + env["PATH"])
        r = subprocess.run(["bash", runner, "tier2", "red-x", "measure-x", "after-x"],
                           env=env2, capture_output=True, text=True)
        rec = _read_or_empty(record)
        chk("a measurement step runs after a red and reports its own verdict",
            "measure-x — ok after" in rec)
        chk("an ordinary step after the red is NOT RUN",
            "after-x" not in rec and re.search(r"NOT RUN\s+-\s+after-x", r.stdout))
        chk("the lane still fails at its FIRST red",
            r.returncode == 1 and "FAILED at step 1 of 3 (red-x)" in r.stdout
            and lane_step_markers.reached_cells(rec).failed_step == "red-x")
    return []


def _cell_steps_mark_cells(chk):
    """#5258: every CELL_STEPS recipe prints `cells started`, through the
    `_lane-cells-started` dependency or the script itself. A cell step that
    does not would read as `ran no cell` on every run, red or green."""
    import shutil
    if not shutil.which("just"):
        return ["[skip] lane-stage: `just` absent — the cell-step marker arm did NOT run"]
    for step in sorted(lane_step_markers.CELL_STEPS):
        out = subprocess.run(["just", "--show", step], cwd=REPO_ROOT,
                             capture_output=True, text=True)
        chk(f"#5258: cell step `{step}` prints `cells started` after its preconditions",
            out.returncode == 0 and ("_lane-cells-started" in out.stdout
                                     or "lane-cells-started.sh" in out.stdout))
    return []


def _ci_just_cell_steps(chk):
    """`CELL_STEPS` is authored; hold it against tier 2's real step array."""
    path = os.path.join(REPO_ROOT, "just", "ci.just")
    with open(path, encoding="utf-8") as fh:
        text = fh.read()
    m = re.search(r"^_matrix-run:.*?^\s*steps=\(([^)]*)\)", text, re.S | re.M)
    chk("just/ci.just: `_matrix-run` has a `steps=(…)` array", m is not None)
    if not m:
        return
    arr = m.group(1).split()
    chk("tier 2's FIRST inner step is a preflight, not a cell — so a red "
        "`just ci matrix` needs the markers to be read",
        arr and arr[0] not in lane_step_markers.CELL_STEPS)
    chk("tier 2's inner steps include a cell `lane_step_markers` recognises",
        any(a in lane_step_markers.CELL_STEPS for a in arr))


def selftest(verbose=False):
    ok = fail = 0

    def chk(desc, cond):
        nonlocal ok, fail
        if verbose or not cond:
            print(f"  {'ok   ' if cond else 'FAIL '} {desc}")
        ok += 1 if cond else 0
        fail += 0 if cond else 1

    # 1. The eight real runs issue 1158 tabulates. Not one is a verdict, and
    #    they stopped at TWO different stages under one flat `failure`.
    for rid, when, steps, want_kind, want_stage in HISTORICAL:
        res = classify(steps, "failure")
        chk(f"{rid} ({when}) -> {want_kind}/{want_stage}",
            res.kind == want_kind and res.stage == want_stage)
    chk("no historical run reached the cells",
        not any(classify(s, "failure").reached_cells for _, _, s, _, _ in HISTORICAL))
    chk("the eight runs split into TWO stages under one `failure` word",
        len({classify(s, "failure").stage for _, _, s, _, _ in HISTORICAL}) == 2)

    # 2. The distinction the whole file exists for.
    ran_and_failed = _steps(("just setup tier2", "success"),
                            ("Verify this runner's labels are true", "success"),
                            ("just build tier2", "success"),
                            ("just ci matrix", "failure"), *_TAIL)
    chk("cells that RAN and failed are a VERDICT, not a no-verdict",
        classify(ran_and_failed, "failure").kind == "verdict-fail")
    chk("...and it reports having reached the cells",
        classify(ran_and_failed, "failure").reached_cells)
    # issue 1671 -- a kept-going build that failed rows, then cells that all
    # passed: a verdict, and a FAILING one, naming the build.
    kept_going = _steps(("just setup tier2", "success"),
                        ("just build tier2", "failure"),
                        ("just ci matrix", "success"), *_TAIL)
    chk("cells that passed after a kept-going build that failed rows are a FAIL verdict",
        classify(kept_going, "failure").kind == "verdict-fail"
        and classify(kept_going, "failure").label == LABELS["verdict-build-rows"]
        and classify(kept_going, "failure").reached_cells)
    chk("...and cells that failed after it are still the cells' verdict",
        classify(_steps(("just setup tier2", "success"),
                        ("just build tier2", "failure"),
                        ("just ci matrix", "failure"), *_TAIL),
                 "failure").label == LABELS["verdict-fail"])
    chk("a run whose cells passed is a verdict too",
        classify(_steps(("just setup tier2", "success"),
                        ("just build tier2", "success"),
                        ("just ci matrix", "success"), *_TAIL),
                 "success").kind == "verdict-pass")

    # 3. The word-boundary trap nightly-triage.py paid for. `run` is a
    #    substring of `runner`; if it were a marker, the single commonest
    #    failure of this lane would classify as a cells verdict — the exact
    #    opposite of the truth.
    chk("`Verify this runner's labels are true` is PROVISIONING, not cells",
        stage_of("Verify this runner's labels are true") == PROVISIONING)
    chk("`just ci matrix` is the cells stage",
        stage_of("just ci matrix") == CELLS)
    chk("`just build tier2` is the build stage",
        stage_of("just build tier2") == BUILD)
    chk("`just setup tier2` is provisioning",
        stage_of("just setup tier2") == PROVISIONING)

    # 4. Housekeeping must not claim a stage. `Sweep orphans and disk` runs
    #    `if: always()` and succeeds on every run including the dead ones.
    for noise in ("Upload junit and logs", "Sweep orphans and disk",
                  "Complete job", "Post Run actions/checkout@v4"):
        chk(f"`{noise}` belongs to no stage", stage_of(noise) is None)

    # 5. A job that died with no failing step tested nothing — the runner or the
    #    container went away. Same call nightly-triage makes.
    chk("a red job with no failing step is a no-verdict",
        classify(_steps(("Set up job", "success")), "failure").kind == "no-verdict")
    chk("...and names no stage rather than inventing one",
        classify([], "failure").label == LABELS["no-verdict-none"])

    # 6. Cancellation is neither a verdict nor a lane defect.
    chk("a cancelled run is reported as cancelled",
        classify(_steps(("just setup tier2", "success"),
                        ("just ci matrix", "cancelled")), "cancelled").kind
        == "cancelled")

    # 7. The FIRST failing step decides: later steps fail because it did.
    chk("the first failing step decides the stage",
        classify(_steps(("just setup tier2", "failure"),
                        ("just build tier2", "failure")), "failure").stage
        == PROVISIONING)

    # 8. An empty outcome (a step that never started) is not a success.
    chk("--report treats an empty outcome as skipped, never as reached",
        classify(_steps(("just setup tier2", "success"),
                        ("just build tier2", "success"),
                        ("just ci matrix", "skipped")), "failure").reached_cells
        is False)

    # 8b. live-peer.yml — phase-433 W5. The lane whose ledger says 20 of 20
    #     cells pass live, and whose single run reached ZERO of them.
    lp = classify(_LIVE_PEER_FIXTURES_DIED, "failure")
    chk("34186427723 (2026-09-08) -> no-verdict/build, not a cell regression",
        lp.kind == "no-verdict" and lp.stage == BUILD)
    chk("...and it names the step that actually stopped it",
        lp.failing_step == "Build the fixtures those rows resolve")
    chk("...and does not claim to have reached the cells",
        lp.reached_cells is False)

    # The rename is load-bearing, so the old spelling is pinned as the
    # misclassification it was. `cells` is the CELLS marker and the classifier
    # takes the most specific stage first, so under the old name a FIXTURE BUILD
    # failure reported as `VERDICT: cells ran and FAILED` — this lane saying the
    # one thing it exists to say, about a run that never started a cell.
    chk("the OLD step name misclassified a fixture build as the cells stage",
        stage_of("Build the fixtures those cells resolve") == CELLS)
    chk("...and the current name does not",
        stage_of("Build the fixtures those rows resolve") == BUILD)
    chk("the old name turned the real run into a false cell regression",
        classify(_LIVE_PEER_34186427723, "failure").kind == "verdict-fail")

    lp2 = classify(_LIVE_PEER_34300486133, "failure")
    chk("34300486133 (2026-09-09) -> no-verdict/build, the run that proved the "
        "stage report works",
        lp2.kind == "no-verdict" and lp2.stage == BUILD)
    chk("the submodule checkout step is provisioning, not a build",
        stage_of("Check out the submodules the fixtures vendor") == PROVISIONING)

    chk("`Run the cells with a recorded PASS` is the cells stage",
        stage_of("Run the cells with a recorded PASS") == CELLS)
    chk("`Report what the ledger claims, before running anything` is provisioning",
        stage_of("Report what the ledger claims, before running anything")
        == PROVISIONING)
    chk("live-peer cells that RAN and failed are a verdict",
        classify(_steps(
            ("Build the nros CLI", "success"),
            ("Report what the ledger claims, before running anything", "success"),
            ("Build the fixtures those rows resolve", "success"),
            ("Run the cells with a recorded PASS", "failure")),
            "failure").kind == "verdict-fail")

    # 8c. phase-441 W4 — the fourth axis. The cells STEP failing is the same
    #     word for "a recorded-passing cell regressed" and for "the cells never
    #     produced a result": a fixture that would not build, a peer that is not
    #     installed, a membership that only skipped. The recipe already knows
    #     (exit 2 vs 1) and the workflow forwards it.
    cells_failed = _steps(
        ("Build the nros CLI", "success"),
        ("Build the fixtures those rows resolve", "success"),
        ("Run the board cells with a recorded PASS", "failure"))
    chk("a cells-step failure with NOTHING said is still a verdict",
        classify(cells_failed, "failure").kind == "verdict-fail")
    said_no = classify(cells_failed, "failure", cells_ran=False)
    chk("...and the SAME steps are a no-verdict when the runner says the cells "
        "did not run",
        said_no.kind == "no-verdict" and said_no.stage == CELLS)
    chk("...which does not claim to have reached the cells",
        said_no.reached_cells is False)
    chk("...and says so in its label",
        said_no.label == LABELS["no-verdict-cells"])
    chk("cells_ran=True changes nothing about a passing lane",
        classify(_steps(("Run the board cells with a recorded PASS", "success")),
                 "success", cells_ran=True).kind == "verdict-pass")

    # 8d. issue 1754 — run 37685900447, job 113013514754, VERBATIM lines from
    #     its job log. `just ci matrix` failed because `check::default` (the
    #     `check fast` preflight, gate `zephyr-workspace-foreign-checkout`)
    #     failed; 0 cells ran, 0 `PASS` lines. The reporter said
    #     `VERDICT: cells ran and FAILED`.
    run_37685900447 = _steps(
        ("just setup tier2", "success"),
        ("Verify this runner's labels are true", "success"),
        ("just build tier2", "success"),
        ("just ci matrix", "failure"))
    pre = lane_step_markers.reached_cells(RUN_37685900447_LOG)
    chk("37685900447's log: the runner says no cell started",
        pre.cells_ran is False and pre.failed_step == "check::default")
    chk("37685900447 without the markers is what it USED to say (the defect)",
        classify(run_37685900447, "failure").kind == "verdict-fail")
    got = classify(run_37685900447, "failure", inner=pre)
    chk("37685900447 with the markers is NOT `cells ran and FAILED`",
        got.label != LABELS["verdict-fail"] and got.kind == "no-verdict")
    chk("...it reads as a preflight failure and names the inner step",
        got.label == LABELS["no-verdict-preflight"]
        and got.failing_step.endswith("check::default")
        and got.reached_cells is False)
    ran = lane_step_markers.reached_cells(
        "==> ci tier2 [1/4] check::default — started 01:00:00Z\n"
        "<== ci tier2 [1/4] check::default — ok after 2m13s (at 01:02:13Z)\n"
        "==> ci tier2 [2/4] rust-rtos-link-check — started 01:02:13Z\n"
        "<== ci tier2 [2/4] rust-rtos-link-check — ok after 9m00s (at 01:11:13Z)\n"
        "==> ci tier2 [3/4] test-all — started 01:11:13Z\n"
        "<== ci tier2 [3/4] test-all — FAILED after 40m00s (at 01:51:13Z)\n")
    chk("a lane whose `test-all` ran and failed is still a VERDICT",
        classify(run_37685900447, "failure", inner=ran).kind == "verdict-fail")
    # GitHub #5363/#5364 -- run 51595304123's tier 2: `test-all` ran its cells
    # and passed, then `check::max-frame` failed. A failing verdict, named for
    # the step that failed, never `cells ran and FAILED`.
    after = lane_step_markers.reached_cells(
        "==> ci tier2 [1/6] check::cli-fresh — started 13:40:00Z\n"
        "<== ci tier2 [1/6] check::cli-fresh — ok after 0m10s (at 13:40:10Z)\n"
        "==> ci tier2 [3/6] test-all — started 13:41:00Z (cells marked)\n"
        "=== ci tier2 [3/6] test-all — cells started 13:41:05Z\n"
        "<== ci tier2 [3/6] test-all — ok after 117m00s (at 15:38:06Z)\n"
        "==> ci tier2 [6/6] check::max-frame — started 15:45:36Z (cells marked)\n"
        "<== ci tier2 [6/6] check::max-frame — FAILED after 0m07s (at 15:45:43Z)\n")
    got = classify(run_37685900447, "failure", inner=after)
    chk("51595304123: cells passed and max-frame failed is a failing verdict "
        "that says so",
        got.kind == "verdict-fail" and got.label == LABELS["verdict-after-cells"]
        and got.failing_step.endswith("check::max-frame") and got.reached_cells is True)
    chk("...and its label is never read as green",
        "cells ran and passed" not in got.label)
    chk("a lane whose `test-all` failed keeps `cells ran and FAILED`",
        classify(run_37685900447, "failure", inner=ran).label == LABELS["verdict-fail"])
    chk("no markers at all keeps the step-outcome answer (nobody said)",
        lane_step_markers.reached_cells("").cells_ran is None)
    _lane_gate_refusal(chk)
    # 10. issue 1790 — THE RUNNER WAS LOST MID-JOB. Run 37893868358, job
    #     `tier 1 (cells)` (113714712359), recorded from `gh run view --json
    #     jobs` on 2026-10-11: `just build tier1` succeeded after 68 minutes,
    #     `just ci tier1 run` was `in_progress` when the runner was stopped,
    #     and the job completed `failure`. Its own reporter never ran, so the
    #     coverage job's name read `DID NOT START`, its summary read `RAN and
    #     FAILED`, and `--history` read `stopped in the build`.
    lost = [{"name": n, "status": st, "conclusion": c} for n, st, c in (
        ("Set up job", "completed", "success"),
        ("Run actions/checkout@v4", "completed", "success"),
        ("just setup tier1", "completed", "success"),
        ("Verify this runner's labels are true", "completed", "success"),
        ("The Zephyr workspace belongs to this checkout", "completed", "success"),
        ("just build tier1", "completed", "success"),
        ("just ci tier1 run", "in_progress", None),
        ("Upload junit and logs", "pending", None),
        ("Sweep orphans and disk", "pending", None),
        ("Which stage did this lane reach?", "pending", None),
        ("Post Run actions/checkout@v4", "pending", None))]
    got = classify(lost, "failure")
    chk("37893868358: a runner lost in the cells is NOT `stopped in the build`",
        got.label == LABELS["no-verdict-runner-lost"] and got.stage == CELLS
        and got.failing_step == "just ci tier1 run" and not got.reached_cells)
    chk("...and the same steps with no `status` keep the old answer (nobody said)",
        classify([{k: v for k, v in x.items() if k != "status"} for x in lost],
                 "failure").label == LABELS["no-verdict-build"])
    chk("a job still running is not a lost runner",
        classify(lost, None).label != LABELS["no-verdict-runner-lost"])
    for line in _lost_runner_reach(chk):
        print(line, file=sys.stderr)

    # 11. issue 1365 — NO RUNNER CLAIMED IT. Job 103881434950 (`tier 2 (1-wise
    #     matrix)`, run-matrix 34814226310), recorded from the jobs API on
    #     2026-11-04: cancelled, `steps` empty, `runner_name` empty, queued
    #     2026-09-14T06:37:05Z and cancelled exactly 24 h later. Its coverage
    #     job printed `cancelled` and passed.
    expired = {"name": "tier 2 (1-wise matrix)", "conclusion": "cancelled",
               "startedAt": "2026-09-14T06:37:05Z",
               "completedAt": "2026-09-15T06:37:06Z", "steps": []}
    got = classify_job(expired)
    chk("103881434950: a job GitHub expired unclaimed says so, with the wait",
        got.label.startswith(LABELS["unclaimed-expired"])
        and "(queued 24h00m)" in got.label and not got.reached_cells)
    superseded = dict(expired, completedAt="2026-09-14T06:49:05Z")
    chk("a job superseded before a runner claimed it is NOT an expiry",
        classify_job(superseded).label.startswith(LABELS["unclaimed"] + " ("))
    chk("a cancelled job WITH steps had a runner, so it is not unclaimed",
        unclaimed_wait(dict(expired, steps=[{"name": "Set up job",
                                             "conclusion": "success"}])) is None)
    chk("a job with no timestamps is not measured as unclaimed (nobody said)",
        unclaimed_wait(dict(expired, completedAt=None)) is None)

    for line in _runner_marker_contract(chk):
        print(line, file=sys.stderr)
    _ci_just_cell_steps(chk)
    for line in _cell_steps_mark_cells(chk):
        print(line)

    # 9. THE MAP IS AUTHORED, SO IT DRIFTS. `--report` is handed step names by
    #    the workflow, and those names are a copy of the workflow's own `- name:`
    #    lines. Rename a step and the copy silently stops matching — the tool
    #    would keep reporting, on a step that no longer exists, and the answer
    #    would be wrong in the safe-looking direction. Same shape as the RMW
    #    parity map reading `gap` for slots that had landed.
    for line in _workflow_consistency(chk):
        print(line, file=sys.stderr)

    # 10. GitHub #7559 — the staged jobs are DERIVED. First a synthetic tree
    #     whose answers are known (the negative control: a staged job with no
    #     row must be refused), then the real one.
    _derived_lane_selftest(chk)
    for line in _derived_lane_coverage(chk):
        print(line, file=sys.stderr)

    if verbose:
        print(f"\n{ok} passed, {fail} failed")
    if fail:
        print("lane-stage self-test: FAILED", file=sys.stderr)
        raise SystemExit(1)
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--report", action="store_true",
                    help="classify the current job from $NROS_LANE_STEPS")
    ap.add_argument("--lane", default="this lane")
    ap.add_argument("--history", action="store_true",
                    help="classify recent runs of a workflow via `gh`")
    ap.add_argument("--workflow", default="run-matrix.yml")
    ap.add_argument("--job", default=None,
                    help="restrict --history to one job name")
    ap.add_argument("--runs", type=int, default=8)
    ap.add_argument("--job-label", action="store_true",
                    help="print the label of job --lane in run --run (issue 1790)")
    ap.add_argument("--run", default=None)
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()

    if args.selftest:
        return selftest(verbose=True)
    # Every invocation proves the classifier still separates the two kinds. It
    # is pure text, so it costs milliseconds.
    selftest()

    if args.report:
        return report(args.lane, os.environ.get("NROS_LANE_STEPS", "[]"))
    if args.history:
        return history(args.workflow, args.runs, args.job)
    if args.job_label:
        if not args.run:
            ap.error("--job-label needs --run <id>")
        return job_label(args.lane, args.run)
    ap.print_help()
    return 0


if __name__ == "__main__":
    sys.exit(main())
