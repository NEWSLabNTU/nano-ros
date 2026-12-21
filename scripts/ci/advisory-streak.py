#!/usr/bin/env python3
"""#6158 -- report an advisory CI job's red STREAK once, to one tracking issue.

The merge queue's L3 job (`queue.yml`) is advisory: no required context, so a
red ejects nothing. Its per-run notice (`queue-l3-advisory.sh`) lands on every
pull request of each red merge group, and on 2026-12-09 that was about 20
comments over 10 hours, each read as one PR's problem. Nothing said "this job
has been red on every run since #5705".

This says it, once per STATE CHANGE:

  red    a job failed on the 2 newest completed runs and the tracking issue's
         last word on it is not `red`: one comment naming the job, the first
         red run, the pull request whose merge group first went red, and the
         first error lines of that run's log;
  green  a job the issue last called `red` succeeded on the newest run: one
         comment naming the run.

Each comment carries a marker; the latest marker per job is the issue's state,
so a re-run of this script (or of the workflow) posts nothing twice. Reads per
call: the run list, the newest two runs' jobs, the tracking issue's comments,
and, only on a red transition, the jobs of the runs back to the last green and
one job log. One write per transition. Nothing polls: automation.yml runs it on
each completed run of the workflow.

Scheduled lanes already have this through `lane-triage.yml` (one issue per red
job), so the caller is the merge queue.

    advisory-streak.py --workflow queue.yml [--dry-run]
    advisory-streak.py --self-test

Never fails its caller on an API error: a notifier that goes red is ignored.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import repo_identity  # noqa: E402

REPO = repo_identity.api_slug("NROS_ADVISORY_REPO")
LABEL = "advisory-streak"
TITLE = "Advisory CI jobs: red streaks (posted once per change)"
STREAK = 2
WALK_CAP = 40
MARK_RE = re.compile(
    r'<!-- advisory-streak workflow=(?P<wf>\S+) job="(?P<job>[^"]*)" state=(?P<state>red|green) '
    r'run=(?P<run>\d+)(?: assignee=(?P<who>\S*))? -->'
)
# On a red post the issue is put where a person sees it: `C-tracking` (set at
# creation) makes the board auto-add it, and the red adds PRIORITY and assigns
# the author of the PR whose merge group went red first, which is GitHub's own
# notification. board-status then reads it as "In progress" (assigned); a
# recovery drops both, so it reads "Todo" with nothing urgent on it.
PRIORITY = "P-high"
TRACKING_LABELS = (LABEL, "C-tracking")
PR_RE = re.compile(r"/pr-(\d+)-")


# ---------------------------------------------------------------- pure part


def counted(conclusion: str | None) -> bool:
    """A run says something about a job only when the job ran to a verdict."""
    return conclusion in ("success", "failure", "timed_out")


def red(conclusion: str | None) -> bool:
    return conclusion in ("failure", "timed_out")


def job_history(runs: list[dict], job: str) -> list[tuple[dict, str]]:
    """`(run, conclusion)` newest first, for the runs where `job` has a verdict."""
    return [(r, r["jobs"][job]) for r in runs if counted(r["jobs"].get(job))]


def decide(runs: list[dict], states: dict[str, str]) -> list[dict]:
    """The transitions to post, from `runs` (newest first, each
    `{id, head_branch, jobs: {name: conclusion}}`) and the issue's last word
    per job (`states`: job -> "red"|"green")."""
    out = []
    jobs = sorted({j for r in runs[:STREAK] for j in r["jobs"]})
    for job in jobs:
        hist = job_history(runs, job)
        if not hist:
            continue
        last = states.get(job)
        if red(hist[0][1]):
            if last == "red" or len(hist) < STREAK or not all(red(c) for _, c in hist[:STREAK]):
                continue
            streak = []
            for r, c in hist:
                if not red(c):
                    break
                streak.append(r)
            first = streak[-1]
            out.append({
                "job": job, "state": "red", "run": first["id"], "count": len(streak),
                "since_bound": len(streak) == len(hist),
                "head_branch": first.get("head_branch", ""),
            })
        elif last == "red":
            out.append({"job": job, "state": "green", "run": hist[0][0]["id"],
                        "head_branch": hist[0][0].get("head_branch", "")})
    return out


def issue_states(comments: list[str], workflow: str) -> dict[str, str]:
    """job -> the state its latest marker on the issue records."""
    return {job: st for job, (st, _who) in issue_marks(comments, workflow).items()}


def issue_marks(comments: list[str], workflow: str) -> dict[str, tuple[str, str]]:
    """job -> (state, assignee) of its latest marker on the issue."""
    marks: dict[str, tuple[str, str]] = {}
    for body in comments:
        for m in MARK_RE.finditer(body):
            if m["wf"] == workflow:
                marks[m["job"]] = (m["state"], m["who"] or "")
    return marks


def assignable(login: str | None) -> str:
    """A PR author a red can be assigned to: a person, never a bot."""
    if not login or login.endswith("[bot]") or login.startswith("app/"):
        return ""
    return login


def pr_of(head_branch: str) -> str | None:
    m = PR_RE.search(head_branch or "")
    return m.group(1) if m else None


def error_lines(printed: str, keep: int = 5) -> str:
    """`log-first-errors.sh`'s matches, without its header line and without a
    workflow step's own script text (a `run:` block's `echo "::error::..."` is
    echoed into the log when the step starts, and matches before any real
    error does)."""
    out = []
    for line in printed.splitlines():
        if line.lower().startswith("first error line") or not line.strip():
            continue
        body = re.sub(r"^\s*\d+:", "", line).strip()
        if body.startswith(("echo ", "printf ")) or "::error::" in body:
            continue
        out.append(body)
    return "\n".join(out[:keep])


def comment(workflow: str, t: dict, run_url: str, errors: str) -> str:
    who = t.get("assignee", "")
    mark = (f'<!-- advisory-streak workflow={workflow} job="{t["job"]}" '
            f'state={t["state"]} run={t["run"]}{f" assignee={who}" if who else ""} -->')
    pr = pr_of(t.get("head_branch", ""))
    if t["state"] == "green":
        lines = [mark, f"**Recovered:** `{t['job']}` (`{workflow}`) is green again "
                 f"at [run {t['run']}]({run_url})."]
        return "\n".join(lines) + "\n"
    since = "at least since" if t.get("since_bound") else "since"
    lines = [
        mark,
        f"**Red streak:** `{t['job']}` (`{workflow}`, advisory) has failed on the last "
        f"{t['count']} completed run(s), {since} [run {t['run']}]({run_url}).",
        "",
        (f"That run's merge group was #{pr}'s, so its merge is the first suspect."
         if pr else "That run is not a merge group's, so no pull request is named."),
        "",
        "It is advisory, so nothing was ejected. This is posted once; the next post "
        "here about this job will be its recovery.",
    ]
    if errors.strip():
        lines += ["", "First error lines of that run:", "", "```", errors.strip(), "```"]
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------- GitHub part


def gh(*args: str) -> str:
    r = subprocess.run(["gh", *args], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args[:3])}: {r.stderr.strip()[:300]}")
    return r.stdout


def run_jobs(run_id: int) -> dict[str, str]:
    data = json.loads(gh("api", f"repos/{REPO}/actions/runs/{run_id}/jobs?per_page=50"))
    return {j["name"]: j.get("conclusion") for j in data.get("jobs", [])}


def job_id(run_id: int, name: str) -> int | None:
    data = json.loads(gh("api", f"repos/{REPO}/actions/runs/{run_id}/jobs?per_page=50"))
    for j in data.get("jobs", []):
        if j["name"] == name:
            return j["id"]
    return None


def first_errors(run_id: int, name: str) -> str:
    jid = job_id(run_id, name)
    if jid is None:
        return ""
    try:
        # A build log carries colour codes, which gh refuses to print unless told.
        log = gh("api", "--allow-escape-sequences", f"repos/{REPO}/actions/jobs/{jid}/logs")
    except RuntimeError:
        return ""
    log = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", log)
    stripped = "\n".join(re.sub(r"^\S+Z ", "", line) for line in log.splitlines())
    with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as fh:
        fh.write(stripped)
        path = fh.name
    try:
        r = subprocess.run(["bash", str(ROOT / "scripts/build/log-first-errors.sh"), path, "8"],
                           capture_output=True, text=True)
        return error_lines(r.stdout)
    finally:
        os.unlink(path)


def tracking_issue(dry_run: bool) -> tuple[int | None, list[str]]:
    found = json.loads(gh("issue", "list", "--repo", REPO, "--label", LABEL, "--state", "open",
                          "--json", "number", "--limit", "5"))
    if found:
        n = min(i["number"] for i in found)
        # The markers are found by regex, so the bodies need no separation.
        text = gh("api", "--paginate", f"repos/{REPO}/issues/{n}/comments?per_page=100",
                  "--jq", ".[].body")
        return n, [text]
    if dry_run:
        return None, []
    labels = [x for lab in TRACKING_LABELS for x in ("--label", lab)]
    url = gh("issue", "create", "--repo", REPO, *labels, "--title", TITLE, "--body",
             "One comment here per state change of an advisory CI job: when it has been "
             "red on two consecutive completed runs, and when it is green again "
             "(`scripts/ci/advisory-streak.py`, #6158). Keep this issue open and pinned; "
             "the latest marker per job is its state.").strip()
    return int(url.rsplit("/", 1)[-1]), []


def main_github(workflow: str, dry_run: bool) -> int:
    data = json.loads(gh("api", f"repos/{REPO}/actions/workflows/{workflow}/runs"
                                f"?status=completed&per_page={WALK_CAP}"))
    listed = [r for r in data.get("workflow_runs", []) if r.get("conclusion") in ("success", "failure")]
    if len(listed) < STREAK:
        print(f"advisory-streak: {len(listed)} completed run(s) of {workflow}; nothing to decide")
        return 0
    issue, comments = tracking_issue(dry_run)
    states = issue_states(comments, workflow)
    marks = issue_marks(comments, workflow)
    runs = []
    for i, r in enumerate(listed):
        runs.append({"id": r["id"], "head_branch": r.get("head_branch", ""),
                     "url": r.get("html_url", ""), "jobs": run_jobs(r["id"])})
        # Only a red transition needs the runs behind the newest two: walk back
        # to the last green of a job that is red on both and not yet reported.
        if i + 1 >= STREAK:
            pending = [t for t in decide(runs, states) if t["state"] == "red"]
            if not pending or all(not t.get("since_bound") for t in pending):
                break
    transitions = decide(runs, states)
    if not transitions:
        print(f"advisory-streak: no state change for {workflow} (issue state: {states or 'none'})")
        return 0
    urls = {r["id"]: r["url"] for r in runs}
    for t in transitions:
        errors = ""
        if t["state"] == "red":
            errors = first_errors(t["run"], t["job"])
            t["assignee"] = pr_author(pr_of(t.get("head_branch", "")))
        else:
            t["assignee"] = marks.get(t["job"], ("", ""))[1]
        body = comment(workflow, t, urls.get(t["run"], ""), errors)
        edit = issue_edit(t)
        if dry_run or issue is None:
            print(f"--- would post to #{issue}:\n{body}--- then: gh issue edit {' '.join(edit)}")
            continue
        gh("issue", "comment", str(issue), "--repo", REPO, "--body", body)
        print(f"advisory-streak: posted {t['state']} for `{t['job']}` to #{issue}")
        try:
            gh("issue", "edit", str(issue), "--repo", REPO, *edit)
        except RuntimeError as e:
            # An author who cannot be assigned (no repository access) must not
            # lose the post; the label half is what the board reads.
            print(f"::warning::advisory-streak: #{issue} edit failed ({e}); retrying without the assignee")
            gh("issue", "edit", str(issue), "--repo", REPO,
               *[a for a in issue_edit({**t, "assignee": ""})])
    return 0


def pr_author(pr: str | None) -> str:
    if not pr:
        return ""
    try:
        return assignable(gh("pr", "view", pr, "--repo", REPO, "--json", "author",
                             "--jq", ".author.login").strip())
    except RuntimeError:
        return ""


def issue_edit(t: dict) -> list[str]:
    """The ONE issue edit a transition makes, beside its comment: a red adds
    PRIORITY and assigns the first red group's author; a recovery removes
    both."""
    flag = "--add" if t["state"] == "red" else "--remove"
    args = [f"{flag}-label", PRIORITY]
    if t.get("assignee"):
        args += [f"{flag}-assignee", t["assignee"]]
    return args


# ---------------------------------------------------------------- self-test


def self_test() -> int:
    fails = 0

    def R(i, l3, cov="success", pr=None):
        return {"id": i, "head_branch": f"gh-readonly-queue/main/pr-{pr or i}-abc",
                "jobs": {"L3": l3, "coverage": cov}}

    def case(label, got, want):
        nonlocal fails
        ok = got == want
        print(f"  {'ok  ' if ok else 'FAIL'} {label}")
        if not ok:
            print(f"       got  {got}\n       want {want}")
            fails += 1

    def brief(ts):
        return [(t["job"], t["state"], t["run"]) for t in ts]

    # Newest first. 12-09: green at 7, red from 8 (#5705's group) on.
    hist = [R(11, "failure"), R(10, "failure"), R(9, "failure"), R(8, "failure", pr=5705),
            R(7, "success")]
    case("a two-run red streak posts once, naming its first red run",
         brief(decide(hist, {})), [("L3", "red", 8)])
    case("the first red run's PR is the merge group's",
         pr_of(decide(hist, {})[0]["head_branch"]), "5705")
    case("one red run is not a streak", brief(decide([R(2, "failure"), R(1, "success")], {})), [])
    case("an already-reported streak posts nothing", brief(decide(hist, {"L3": "red"})), [])
    case("a reported streak that turns green posts its recovery",
         brief(decide([R(12, "success")] + hist, {"L3": "red"})), [("L3", "green", 12)])
    case("green with no red on record posts nothing",
         brief(decide([R(12, "success")] + hist, {"L3": "green"})), [])
    case("a cancelled or skipped run says nothing about the job",
         brief(decide([R(3, "cancelled"), R(2, "failure"), R(1, "failure"), R(0, "success")], {})),
         [("L3", "red", 1)])
    case("a recovery after a reported red re-arms: the next streak posts again",
         brief(decide([R(15, "failure"), R(14, "failure"), R(13, "success")], {"L3": "green"})),
         [("L3", "red", 14)])
    marks = [comment("queue.yml", {"job": "L3 (cross build + link)", "state": "red", "run": 8,
                                    "count": 4, "head_branch": "x/pr-5705-y"}, "u", ""),
             comment("queue.yml", {"job": "L3 (cross build + link)", "state": "green", "run": 12,
                                    "head_branch": ""}, "u", "")]
    case("the latest marker per job is the issue's state",
         issue_states(marks, "queue.yml"), {"L3 (cross build + link)": "green"})
    case("another workflow's markers are not this one's", issue_states(marks, "nightly.yml"), {})
    body = comment("queue.yml", {"job": "L3", "state": "red", "run": 8, "count": 4,
                                  "head_branch": "gh-readonly-queue/main/pr-5705-a"}, "u", "error: x")
    case("the red comment names the PR, the run and the error line",
         all(s in body for s in ("#5705", "run 8", "error: x", "advisory")), True)
    printed = ("first error line(s) in /tmp/x.log:\n"
               '  25:  echo "::error::the job workspace is not empty"\n'
               "  7022:collect2: error: ld returned 1 exit status\n")
    case("error lines drop the header and a step's echoed script",
         error_lines(printed), "collect2: error: ld returned 1 exit status")
    case("a bot author is never assigned", [assignable(x) for x in
                                              ("dependabot[bot]", "app/x", "", None, "alice")],
         ["", "", "", "", "alice"])
    red_t = {"job": "L3", "state": "red", "run": 8, "count": 2,
             "head_branch": "q/pr-5705-a", "assignee": "alice"}
    marks2 = [comment("queue.yml", red_t, "u", "")]
    case("a red marker records whom it assigned",
         issue_marks(marks2, "queue.yml"), {"L3": ("red", "alice")})
    case("a red edit adds the priority and the assignee",
         issue_edit(red_t), ["--add-label", "P-high", "--add-assignee", "alice"])
    case("a recovery removes both",
         issue_edit({"job": "L3", "state": "green", "run": 9, "assignee": "alice"}),
         ["--remove-label", "P-high", "--remove-assignee", "alice"])
    case("no assignable author: the edit is the label alone",
         issue_edit({**red_t, "assignee": ""}), ["--add-label", "P-high"])
    case("an old marker with no assignee still parses",
         issue_marks(['<!-- advisory-streak workflow=queue.yml job="L3" state=red run=8 -->'],
                     "queue.yml"), {"L3": ("red", "")})
    print(f"advisory-streak self-test: {'OK' if not fails else 'FAILED'}")
    return 1 if fails else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workflow")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    # The negative control runs on the normal path too (check-gate-selftests).
    if self_test() != 0:
        return 1
    if a.self_test:
        return 0
    if not a.workflow:
        ap.error("--workflow is required")
    try:
        return main_github(a.workflow, a.dry_run)
    except (RuntimeError, json.JSONDecodeError, KeyError) as e:
        print(f"::warning::advisory-streak could not decide or post: {e}")
        return 0


if __name__ == "__main__":
    sys.exit(main())
