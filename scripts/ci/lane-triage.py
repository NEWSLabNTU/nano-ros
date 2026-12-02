#!/usr/bin/env python3
"""lane-triage — a red release lane gets a re-run or an issue, the same day.

RFC-0148 D8 / phase-595 W9. `lane-triage.yml` runs this when a scheduled run of
a release lane (`LANES` in scripts/release/release-lanes-green.py) completes
red. Each failed job is classified by its failed STEP, with the same classifier
`just nightly-triage` uses (`classify` + `reclassify_from_log`), so the two
never disagree about what a red means:

  no-verdict  the job never reached what it tests (provisioning, runner, a
              preflight before any cell). On the run's FIRST attempt the run
              gets ONE `gh run rerun --failed`. A second no-verdict is not
              re-run again; it gets an issue (A-infra), because an infra red
              that recurs is a lane to repair.
  verdict     the job ran and failed. It gets an issue (C-bug), and it is
              NEVER re-run: no retries (`check-nextest-no-retries`). Whether it
              is a flake is decided by a solo re-run of the failing tests
              (#5224's `just retest-failures-solo` + `flake-triage.py`), and a
              flake goes into quarantine with that issue's number.

One issue per (lane, job). A job already red with an open issue gets a comment
naming the new run, so a standing red reads as one thread, not a new issue a
night. Which workflows are lanes comes from `LANES`, never a second list; the
gate checks `lane-triage.yml`'s trigger names every one of them.

A scheduled job that is NOT a release lane (#5205: run-matrix's pairwise
cover, every job of `weekly`) gets the same classifier and the same re-run
rule under its own title, `Red scheduled lane: <workflow>, job `<job>``, so
a standing red there is one open issue too. The re-run decision is taken over
EVERY red job of the run at once, because `gh run rerun --failed` re-runs all
of them: a release-lane infra red beside a non-release verdict red is not
re-run. The scheduled workflows that are not triaged are in TRIAGE_EXEMPT,
each with why; the gate derives the scheduled set from the workflows'
`schedule:` triggers, so a new one must be watched or exempted.

  lane-triage.py --run-id N [--repo O/R] [--dry-run]
  lane-triage.py --self-test
  lane-triage.py --gate     self-test, then the tree (the trigger covers LANES)
"""
import argparse
import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
WF = ROOT / ".github" / "workflows"


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


triage = _load("nightly_triage", HERE / "nightly-triage.py")
lanes_green = _load("release_lanes_green", ROOT / "scripts" / "release" / "release-lanes-green.py")
LANES = lanes_green.LANES
TITLE_PREFIX = "Red release lane:"
SCHEDULED_PREFIX = "Red scheduled lane:"

# Scheduled workflows this does not triage, each with why. Everything else
# with a `schedule:` trigger is watched by lane-triage.yml (`tree_problems`).
TRIAGE_EXEMPT = {
    "runner-watchdog.yml": "polls the self-hosted runners every 15 min and tests no commit; a "
                           "red there is the runner alert itself, and an issue comment per "
                           "poll would be noise",
    "issues-mirror.yml": "repository plumbing every 10 min (#5208 W11c) that tests no commit",
    "automation.yml": "repository plumbing (phase-559 W8): the PR verdict sweep and the "
                      "monthly roadmap audit judge no code",
}


def lane_jobs(workflow_file):
    """{job name or None: lane name} for one workflow file. None = whole run."""
    return {job: name for name, wf, job in LANES if wf == workflow_file}


def in_lane(job_name, jobs_of_lane):
    """Does a job belong to the lane? A whole-run lane owns every job."""
    return None in jobs_of_lane or job_name in jobs_of_lane


def lane_of(job_name, jobs_of_lane):
    return jobs_of_lane.get(job_name) or jobs_of_lane.get(None)


def lane_key(wf_name, job, of_lane):
    """(lane, is it a release lane) for one red job: a LANES job keeps its
    release lane; any other job is its own scheduled lane under the workflow."""
    if in_lane(job, of_lane):
        return lane_of(job, of_lane), True
    return wf_name, False


def scheduled_workflows(wf_dir=WF):
    """{file: `name:`} of every workflow with a `schedule:` trigger."""
    import yaml
    out = {}
    for f in sorted(wf_dir.glob("*.yml")):
        d = yaml.safe_load(f.read_text()) or {}
        on = d.get("on") or d.get(True) or {}
        if isinstance(on, dict) and "schedule" in on:
            out[f.name] = d.get("name") or f.name
    return out


def decide(classified, attempt):
    """('rerun' | 'issues' | 'none', [(job, kind, why)]).

    `classified` is [(job name, kind, why)] for EVERY job of the run: the
    re-run is `gh run rerun --failed`, which re-runs every red job, so it is
    decided over all of them.
    """
    red = [c for c in classified if c[1] in ("verdict", "no-verdict")]
    if not red:
        return "none", []
    if attempt == 1 and all(k == "no-verdict" for _, k, _ in red):
        return "rerun", red
    return "issues", red


def issue_title(lane, job, release=True):
    return f"{TITLE_PREFIX if release else SCHEDULED_PREFIX} {lane}, job `{job}`"


def issue_body(lane, job, kind, why, run, attempt, release=True):
    url = run.get("url") or ""
    sha = (run.get("headSha") or "")[:10]
    if kind == "no-verdict":
        what = (f"The job never reached what it tests: `{why}`. "
                + ("It was re-run once automatically and went red again, so this infra red recurs: "
                   "repair the lane." if attempt > 1 else "Repair the lane."))
        cls = "infra"
    else:
        what = (f"The job ran and failed in `{why}`. It is NOT re-run automatically (no retries). "
                "Classify it within one working day: reproduce the failing tests solo "
                "(`just retest-failures-solo` + `scripts/test/flake-triage.py`); FLAKE goes into "
                "quarantine with THIS issue's number, DEFECT gets a fix on main.")
        cls = "verdict"
    return "\n".join([
        (f"Scheduled release lane **{lane}** went red (RFC-0148 D8; filed by `lane-triage.yml`)."
         if release else
         f"Scheduled lane **{lane}** went red (#5205; not a release lane; filed by "
         "`lane-triage.yml`)."),
        "",
        f"- run: {url} (attempt {attempt}), commit `{sha}`",
        f"- job: `{job}`, class: **{cls}**",
        "",
        what,
        "",
        "A later red of the same job is added here as a comment, not as a new issue.",
    ])


def labels_for(kind):
    return ["A-ci", "A-infra"] if kind == "no-verdict" else ["A-ci", "C-bug"]


def gh(args, dry, mutate=False):
    if dry and mutate:
        print("DRY: gh " + " ".join(args))
        return ""
    out = subprocess.run(["gh", *args], capture_output=True, text=True, timeout=180)
    if out.returncode != 0:
        raise SystemExit(f"::error::gh {' '.join(args[:3])} failed: {out.stderr.strip()[:300]}")
    return out.stdout


def open_issue_number(repo, title):
    found = json.loads(gh(["issue", "list", "--repo", repo, "--state", "open", "--search",
                           f'in:title "{title}"', "--json", "number,title"], False) or "[]")
    for i in found:
        if i["title"] == title:
            return i["number"]
    return None


def run_live(repo, run_id, dry):
    meta = json.loads(gh(["api", f"repos/{repo}/actions/runs/{run_id}"], False))
    jobs = json.loads(gh(["run", "view", str(run_id), "--repo", repo, "--json", "jobs"], False))
    run = {"url": meta.get("html_url"), "headSha": meta.get("head_sha"),
           "attempt": meta.get("run_attempt"), "jobs": jobs.get("jobs", [])}
    wf_file = Path((meta.get("path") or "").split("@")[0]).name
    if wf_file in TRIAGE_EXEMPT:
        print(f"lane-triage: {wf_file} is not triaged: {TRIAGE_EXEMPT[wf_file]}")
        return 0
    of_lane = lane_jobs(wf_file)
    wf_name = meta.get("name") or wf_file
    attempt = int(run.get("attempt") or 1)
    triage.REPO = repo
    classified = []
    for j in run.get("jobs", []):
        kind, why = triage.classify(j)
        if kind == "verdict":
            kind, why = triage.reclassify_from_log(kind, why, triage.failed_log(j))
        classified.append((j.get("name"), kind, why))
    action, red = decide(classified, attempt)
    print(f"lane-triage: run {run_id} ({wf_file}, attempt {attempt}): {action}")
    for job, kind, why in red:
        print(f"  {kind:10s} {job}: {why}")
    if action == "rerun":
        gh(["run", "rerun", str(run_id), "--repo", repo, "--failed"], dry, mutate=True)
    elif action == "issues":
        for job, kind, why in red:
            lane, release = lane_key(wf_name, job, of_lane)
            title = issue_title(lane, job, release)
            n = None if dry else open_issue_number(repo, title)
            body = issue_body(lane, job, kind, why, run, attempt, release)
            if n:
                gh(["issue", "comment", str(n), "--repo", repo, "--body", body], dry, mutate=True)
                print(f"  commented on #{n}")
            else:
                args = ["issue", "create", "--repo", repo, "--title", title, "--body", body]
                for lab in labels_for(kind):
                    args += ["--label", lab]
                print("  " + (gh(args, dry, mutate=True).strip() or "(dry run: would create)"))
    return 0


def tree_problems(wf_dir=WF):
    """lane-triage.yml's `workflow_run` names every LANES workflow, by its `name:`."""
    import yaml
    out = []
    me = yaml.safe_load((wf_dir / "lane-triage.yml").read_text()) or {}
    on = me.get("on") or me.get(True) or {}
    watched = set(((on.get("workflow_run") or {}).get("workflows")) or [])
    for wf in sorted({wf for _, wf, _ in LANES}):
        name = (yaml.safe_load((wf_dir / wf).read_text()) or {}).get("name")
        if name not in watched:
            out.append(f"lane-triage.yml does not watch `{name}` ({wf}), a release lane in LANES")
    sched = scheduled_workflows(wf_dir)
    for wf, name in sched.items():
        if wf in TRIAGE_EXEMPT:
            if name in watched:
                out.append(f"lane-triage.yml watches `{name}` ({wf}), which TRIAGE_EXEMPT exempts")
        elif name not in watched:
            out.append(f"lane-triage.yml does not watch `{name}` ({wf}), a scheduled workflow; "
                       "watch it or add it to TRIAGE_EXEMPT with why")
    for wf in sorted(set(TRIAGE_EXEMPT) - set(sched)):
        out.append(f"TRIAGE_EXEMPT names {wf}, which has no `schedule:` trigger; remove it")
    text = (wf_dir / "lane-triage.yml").read_text()
    for needle in ("lane-triage.py", "schedule"):
        if needle not in text:
            out.append(f"lane-triage.yml no longer mentions `{needle}`")
    return out


def self_test():
    nv = lambda j: (j, "no-verdict", "Set up Zephyr")  # noqa: E731
    vd = lambda j: (j, "verdict", "just ci tier1 run")  # noqa: E731
    ok = lambda j: (j, "pass", "")  # noqa: E731
    rm = lane_jobs("run-matrix.yml")
    cases = [
        ("all green: nothing", decide([ok("a")], 1)[0] == "none"),
        ("infra only, first attempt: one re-run", decide([nv("a"), nv("b")], 1)[0] == "rerun"),
        ("infra only, second attempt: issues, never a second re-run",
         decide([nv("a")], 2)[0] == "issues"),
        ("any verdict: issues, never a re-run", decide([nv("a"), vd("b")], 1)[0] == "issues"),
        ("a verdict alone: issues", decide([vd("a")], 1) == ("issues", [vd("a")])),
        ("passing jobs are not reported", decide([vd("a"), ok("b")], 1)[1] == [vd("a")]),
        ("a non-lane workflow has no lane jobs", lane_jobs("gate.yml") == {}),
        ("run-matrix: tier 1 is a lane job", in_lane("tier 1 (cells)", rm)),
        ("run-matrix: the pairwise job is not a release lane",
         not in_lane("tier 2 nightly (pairwise cover)", rm)),
        ("nightly owns every job", in_lane("anything", lane_jobs("nightly.yml"))),
        ("the lane name follows the job", lane_of("tier 2 (1-wise matrix)", rm) == "tier 2"),
        ("a non-release job is its own scheduled lane, under the workflow",
         lane_key("run-matrix", "tier 2 nightly (pairwise cover)", rm) == ("run-matrix", False)),
        ("a release job keeps its release lane",
         lane_key("run-matrix", "tier 1 (cells)", rm) == ("tier 1", True)),
        ("every job of a workflow with no LANES entry is a scheduled lane",
         lane_key("weekly", "next-stable", lane_jobs("weekly.yml")) == ("weekly", False)),
        ("the two kinds of lane never share a title",
         issue_title("x", "j", True) != issue_title("x", "j", False)
         and issue_title("x", "j", False).startswith(SCHEDULED_PREFIX)),
        ("a scheduled-lane issue does not claim to be a release lane",
         "release lane **" not in issue_body("x", "j", "verdict", "s", {}, 1, release=False)),
        ("a release infra red beside a non-release verdict red is not re-run",
         decide([nv("tier 1 (cells)"), vd("tier 2 nightly (pairwise cover)")], 1)[0] == "issues"),
        ("the plumbing workflows are exempt, each with why",
         all(TRIAGE_EXEMPT.get(w) for w in ("runner-watchdog.yml", "issues-mirror.yml",
                                             "automation.yml"))),
        ("titles are stable per (lane, job)",
         issue_title("tier 1", "tier 1 (cells)") == issue_title("tier 1", "tier 1 (cells)")),
        ("an infra issue says re-run already happened on attempt 2",
         "re-run once" in issue_body("x", "j", "no-verdict", "s", {}, 2)),
        ("a verdict issue names the solo-retest triage",
         "flake-triage.py" in issue_body("x", "j", "verdict", "s", {}, 1)),
        ("labels: infra vs bug", labels_for("no-verdict") != labels_for("verdict")),
        # The shared classifier, so lane-triage and nightly-triage agree.
        ("classifier: a failed setup step is no-verdict",
         triage.classify({"conclusion": "failure", "steps": [
             {"name": "Set up Zephyr 3.7 workspace", "conclusion": "failure"}]})[0] == "no-verdict"),
        ("classifier: a failed test step is a verdict",
         triage.classify({"conclusion": "failure", "steps": [
             {"name": "just ci tier1 run", "conclusion": "failure"}]})[0] == "verdict"),
    ]
    failed = [n for n, good in cases if not good]
    if failed:
        print("lane-triage: SELFTEST FAILED -- " + "; ".join(failed), file=sys.stderr)
        return 1
    print(f"lane-triage: selftest OK ({len(cases)} cases)")
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if argv == ["--gate"]:
        if self_test():
            return 1
        bad = tree_problems()
        for b in bad:
            print(f"check-lane-triage: FAILED -- {b}", file=sys.stderr)
        if bad:
            return 1
        print("check-lane-triage: OK (selftest; lane-triage.yml watches every LANES workflow and "
              "every other scheduled workflow, except TRIAGE_EXEMPT)")
        return 0
    p = argparse.ArgumentParser()
    p.add_argument("--run-id", required=True)
    p.add_argument("--repo", default="NEWSLabNTU/nano-ros")
    p.add_argument("--dry-run", action="store_true")
    a = p.parse_args(argv)
    if not re.fullmatch(r"\d+", a.run_id):
        raise SystemExit(f"--run-id {a.run_id!r} is not a run id")
    return run_live(a.repo, a.run_id, a.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
