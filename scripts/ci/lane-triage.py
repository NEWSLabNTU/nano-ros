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
              that recurs is a lane to repair. EXCEPT a red in the lane's
              PREFLIGHT (issue 1754): that runs this repository's own code
              (the fixture build, the gates) before any cell, so its issue is
              filed as a likely DEFECT (C-bug), not infra (#5362/#5363 were a
              fixture row that no longer built, filed as infra).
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
a standing red there is one open issue too. The legs of one MATRIX job share
that issue: `<job>` is the job's name template up to its first `${{` (the
eight `book probe — <platform>` legs of `weekly` are `book probe`), and the
issue lists each red leg with its own class and failed step. The re-run decision is taken over
EVERY red job of the run at once, because `gh run rerun --failed` re-runs all
of them: a release-lane infra red beside a non-release verdict red is not
re-run. The scheduled workflows that are not triaged are in TRIAGE_EXEMPT,
each with why; the gate derives the scheduled set from the workflows'
`schedule:` triggers, so a new one must be watched or exempted.

phase-596 W8 (#5205) adds three things:
  * a verdict red whose job re-ran its failures solo (`flake-triage-<job>`
    artifact, .github/actions/flake-triage) is filed as FLAKE or DEFECT, and a
    FLAKE's drafted quarantine entry gets `issue = "#<this issue>"`;
  * the acceptance drill (`lane-triage-drill.yml`), triaged only when
    dispatched on a `drill/*` branch, files `[drill] ...` issues and closes them;
  * `--audit HOURS` lists every red scheduled run of the window that no issue
    names (lane-triage.yml runs it after each scheduled triage).
The issues are GitHub issues, the post-W11e route, with the repo's own token.

  lane-triage.py --run-id N [--repo O/R] [--dry-run]
  lane-triage.py --audit HOURS [--repo O/R]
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
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import repo_identity  # noqa: E402
from issue_roles import ROLES, defaults_in  # noqa: E402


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

# phase-596 W8 (#5205). A red job that re-ran its failures solo publishes the
# triage as an artifact named `flake-triage-<job>`, with the job's display name
# in `job.txt` (.github/actions/flake-triage). The drill plants one red of each
# class; its issues are titled `[drill] ...` and closed as soon as they are
# filed, and only a dispatched run on a `drill/*` branch is triaged.
FLAKE_ARTIFACT = "flake-triage-"
DRILL_WORKFLOW = "lane-triage-drill.yml"
DRILL_PREFIX = "[drill] "

# Scheduled workflows this does not triage, each with why. Everything else
# with a `schedule:` trigger is watched by lane-triage.yml (`tree_problems`).
TRIAGE_EXEMPT = {
    "runner-watchdog.yml": "polls the self-hosted runners every 15 min and tests no commit; a "
                           "red there is the runner alert itself, and an issue comment per "
                           "poll would be noise",
    "issues-mirror.yml": "repository plumbing every 10 min (#5208 W11c) that tests no commit",
    "automation.yml": "repository plumbing (phase-559 W8): the PR verdict sweep and the "
                      "monthly roadmap audit judge no code",
    "release-nightly.yml": "its schedule runs only the `watch` job's stale-nightly check, "
                           "which files its own `Missed nightly` issue; triaging it here too "
                           "would file the same night twice",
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


def matrix_prefixes(workflow_file, wf_dir=WF):
    """The fixed part of every matrix job's name in one workflow: its name
    template up to the first `${{`, or for an unnamed matrix job the job key
    (GitHub names its legs `<key> (<values>)`). Empty prefixes are dropped,
    so a job named only by a matrix value is never grouped."""
    import yaml
    path = wf_dir / workflow_file
    if not path.is_file():
        return []
    out = []
    for key, spec in ((yaml.safe_load(path.read_text()) or {}).get("jobs") or {}).items():
        if not isinstance(spec, dict) or "matrix" not in (spec.get("strategy") or {}):
            continue
        name = str(spec.get("name") or "")
        pre = (name.split("${{", 1)[0] if "${{" in name else (name or key)).rstrip(" —–-/([:")
        if pre:
            out.append(pre)
    return out


def job_group(job, prefixes):
    """The issue a red job files under: its matrix job's prefix, else itself."""
    hits = [p for p in prefixes if job == p or job.startswith(p + " ")]
    return max(hits, key=len) if hits else job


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


def issue_groups(red, wf_name, of_lane, prefixes):
    """[(lane, job, kind, why, release, legs)], one per issue to file.

    A release-lane job is its own issue, as before. Non-release red jobs are
    grouped by their matrix job (`job_group`): one issue per group, a verdict
    if any leg is one, and `legs` lists every red leg when there is more than
    one job in it, or the leg's name differs from the group's."""
    out, groups = [], {}
    for job, kind, why in red:
        lane, release = lane_key(wf_name, job, of_lane)
        if release:
            out.append((lane, job, kind, why, True, None))
        else:
            groups.setdefault((lane, job_group(job, prefixes)), []).append((job, kind, why))
    for (lane, group), members in groups.items():
        kind = "verdict" if any(k == "verdict" for _, k, _ in members) else "no-verdict"
        why = next(w for _, k, w in members if k == kind)
        legs = members if (len(members) > 1 or members[0][0] != group) else None
        out.append((lane, group, kind, why, False, legs))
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


def preflight(kind, why):
    """A no-verdict that stopped in the lane's preflight, which builds and
    checks this repository's code: no verdict about the cells, and not infra
    either until its log says so."""
    return kind == "no-verdict" and triage.is_preflight(why)


def solo_verdicts(md):
    """The verdict column of a flake-triage.md table: {FLAKE, DEFECT, NOT RE-RUN: n}."""
    out = {}
    for m in re.finditer(r"^\|[^\n]*\|\s*\*\*(FLAKE|DEFECT|NOT RE-RUN)\*\*\s*\|", md or "", re.M):
        out[m.group(1)] = out.get(m.group(1), 0) + 1
    return out


def solo_class(reports):
    """'defect' if any test failed solo too, 'flake' if every re-run test passed
    solo, else '' (no report, or nothing re-run): the solo re-run's call."""
    seen = {}
    for md in reports:
        for k, n in solo_verdicts(md).items():
            seen[k] = seen.get(k, 0) + n
    if seen.get("DEFECT"):
        return "defect"
    if seen.get("FLAKE"):
        return "flake"
    return ""


def fill_issue(md, number):
    """flake-triage.py leaves a placeholder `issue` (`"NNNN"`, or `"#N"` once
    phase-596 W7 lands); a lane issue IS the entry's issue, and
    check-flake-quarantine resolves `#N` through issue_status.py."""
    if not number:
        return md
    return re.sub(r'^issue = "(?:NNNN|#N)"$', f'issue = "#{number}"', md, flags=re.M)


def issue_body(lane, job, kind, why, run, attempt, release=True, legs=None, solo=None,
               number=None):
    url = run.get("url") or ""
    sha = (run.get("headSha") or "")[:10]
    if preflight(kind, why):
        what = (f"The job never reached a cell: `{why}`. A preflight builds and checks this "
                "repository's own code (the fixture build, the gates), so read this as a DEFECT "
                "on main until its log says otherwise: reproduce the failed preflight step on "
                "the run's commit. Only a failure outside the repository's code (disk, network, "
                "a dead runner) makes it infra; relabel it A-infra then."
                + (" It was re-run once automatically and went red again." if attempt > 1 else ""))
        cls = "no verdict: preflight"
    elif kind == "no-verdict":
        what = (f"The job never reached what it tests: `{why}`. "
                + ("It was re-run once automatically and went red again, so this infra red recurs: "
                   "repair the lane." if attempt > 1 else "Repair the lane."))
        cls = "infra"
    else:
        call = solo_class(solo or [])
        if call == "flake":
            what = (f"The job ran and failed in `{why}`. Its failures were re-run solo on the "
                    "same runner and PASSED: a start race or load flake. The red verdict stands "
                    "(no retries). Land the drafted entry below in "
                    "`.config/flake-quarantine.toml` within the hour, its `issue` is this issue, "
                    "then fix the race.")
            cls = "verdict, FLAKE by its solo re-run"
        elif call == "defect":
            what = (f"The job ran and failed in `{why}`. Its failures were re-run solo on the "
                    "same runner and FAILED again: a DEFECT. Fix it on main; never quarantine it.")
            cls = "verdict, DEFECT by its solo re-run"
        else:
            what = (f"The job ran and failed in `{why}`. It is NOT re-run automatically (no "
                    "retries). Classify it within one working day: reproduce the failing tests "
                    "solo (`just retest-failures-solo` + `scripts/test/flake-triage.py`); FLAKE "
                    "goes into quarantine with THIS issue's number, DEFECT gets a fix on main.")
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
        *([] if not legs else ["", "Red legs of this matrix job:",
                              *[f"- `{n}`: {k}, `{w}`" for n, k, w in legs]]),
        *([] if not solo else ["", "Solo re-run (`flake-triage.py`, published by the job):", "",
                               *[fill_issue(md, number).rstrip() for md in solo]]),
        "",
        "A later red of the same job is added here as a comment, not as a new issue.",
    ])


# A FLAKE (the job's red tests all passed when re-run solo) is labelled C-flake,
# so phase-596 W7's flakes-per-week count can read it off the issues; a DEFECT,
# and a verdict red with no solo report, stay C-bug.
FLAKE_LABEL_LOOK = ("c5def5", "Category: flaky test (failed under load, passed when re-run solo)")


def labels_for(kind, why="", solo=""):
    """`solo` is solo_class() of the job's reports: 'flake', 'defect' or ''."""
    if kind == "no-verdict" and not preflight(kind, why):
        return [ROLES.ci, ROLES.infra]
    if kind == "verdict" and solo == "flake":
        return [ROLES.ci, ROLES.flake]
    return [ROLES.ci, ROLES.bug]


def ensure_label(repo, label, dry):
    """Create the flake label on first use; every other label already exists."""
    if label != ROLES.flake or dry:
        return
    have = gh(["label", "list", "--repo", repo, "--search", label, "--json", "name",
               "--jq", ".[].name"], dry)
    if label not in have.split():
        gh(["label", "create", label, "--repo", repo, "--color", FLAKE_LABEL_LOOK[0],
            "--description", FLAKE_LABEL_LOOK[1]], dry, mutate=True)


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


def flake_reports(repo, run_id):
    """{job display name: flake-triage.md} from the run's `flake-triage-*` artifacts."""
    import tempfile
    arts = json.loads(gh(["api", f"repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100"],
                         False) or "{}").get("artifacts", [])
    out = {}
    for a in arts:
        name = a.get("name") or ""
        if not name.startswith(FLAKE_ARTIFACT) or a.get("expired"):
            continue
        with tempfile.TemporaryDirectory() as d:
            try:
                gh(["run", "download", str(run_id), "--repo", repo, "--name", name, "--dir", d],
                   False)
            except SystemExit as e:  # a report that cannot be read classifies nothing
                print(f"lane-triage: could not read {name}: {e}")
                continue
            try:
                job = (Path(d) / "job.txt").read_text().strip()
                md = (Path(d) / "flake-triage.md").read_text()
            except OSError:
                continue
        out.setdefault(job, []).append(md)
    return out


def reports_for(reports, job, legs):
    names = [n for n, _, _ in legs] if legs else [job]
    return [md for n in names for md in reports.get(n, [])]


def is_drill(meta):
    """A drill run lane-triage acts on: the drill workflow, dispatched, on drill/*."""
    wf_file = Path((meta.get("path") or "").split("@")[0]).name
    return (wf_file == DRILL_WORKFLOW and meta.get("event") == "workflow_dispatch"
            and (meta.get("head_branch") or "").startswith("drill/"))


def audit_gaps(runs, mentioned, now, settle_s=1800):
    """Red scheduled runs with no issue naming them, past the settle window
    (a run that just ended may still be in its own triage)."""
    import datetime
    out = []
    for r in runs:
        try:
            ended = datetime.datetime.fromisoformat((r.get("updatedAt") or "").replace("Z", "+00:00"))
        except ValueError:
            ended = now
        if (now - ended).total_seconds() < settle_s:
            continue
        if str(r.get("databaseId")) not in mentioned:
            out.append(r)
    return out


def watched_workflows(wf_dir=WF):
    import yaml
    me = yaml.safe_load((wf_dir / "lane-triage.yml").read_text()) or {}
    on = me.get("on") or me.get(True) or {}
    drill = (yaml.safe_load((wf_dir / DRILL_WORKFLOW).read_text()) or {}).get("name")
    return [w for w in ((on.get("workflow_run") or {}).get("workflows") or []) if w != drill]


def audit_live(repo, hours):
    """G3 of W8: every red scheduled run of the last `hours` has an issue, or was
    re-run green (a green re-run is no longer a red run). Reports; exit 0."""
    import datetime
    now = datetime.datetime.now(datetime.timezone.utc)
    since = (now - datetime.timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ")
    runs = []
    for wf in watched_workflows():
        runs += json.loads(gh(["run", "list", "--repo", repo, "--workflow", wf, "--event",
                               "schedule", "--status", "failure", "--created", f">={since}",
                               "--limit", "50", "--json",
                               "databaseId,workflowName,url,updatedAt"], False) or "[]")
    mentioned = set()
    for r in runs:
        rid = str(r.get("databaseId"))
        hit = json.loads(gh(["issue", "list", "--repo", repo, "--state", "all", "--search",
                             f'"{rid}" in:body,comments', "--json", "number"], False) or "[]")
        if hit:
            mentioned.add(rid)
    gaps = audit_gaps(runs, mentioned, now)
    print(f"lane-triage audit: {len(runs)} red scheduled run(s) in the last {hours} h, "
          f"{len(gaps)} with no issue")
    for r in gaps:
        print(f"::warning::red scheduled run with no issue: {r.get('workflowName')} {r.get('url')}")
    return 0


def run_live(repo, run_id, dry):
    meta = json.loads(gh(["api", f"repos/{repo}/actions/runs/{run_id}"], False))
    jobs = json.loads(gh(["run", "view", str(run_id), "--repo", repo, "--json", "jobs"], False))
    run = {"url": meta.get("html_url"), "headSha": meta.get("head_sha"),
           "attempt": meta.get("run_attempt"), "jobs": jobs.get("jobs", [])}
    wf_file = Path((meta.get("path") or "").split("@")[0]).name
    drill = is_drill(meta)
    if wf_file == DRILL_WORKFLOW and not drill:
        print(f"lane-triage: {wf_file} is triaged only when dispatched on a drill/* branch")
        return 0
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
        reports = flake_reports(repo, run_id) if any(k == "verdict" for _, k, _ in red) else {}
        for lane, job, kind, why, release, legs in issue_groups(
                red, wf_name, of_lane, matrix_prefixes(wf_file)):
            title = (DRILL_PREFIX if drill else "") + issue_title(lane, job, release)
            solo = reports_for(reports, job, legs) if kind == "verdict" else []
            n = None if dry else open_issue_number(repo, title)
            if n:
                body = issue_body(lane, job, kind, why, run, attempt, release, legs, solo, n)
                gh(["issue", "comment", str(n), "--repo", repo, "--body", body], dry, mutate=True)
                print(f"  commented on #{n}")
            else:
                body = issue_body(lane, job, kind, why, run, attempt, release, legs, solo)
                args = ["issue", "create", "--repo", repo, "--title", title, "--body", body]
                for lab in labels_for(kind, why, solo_class(solo)):
                    ensure_label(repo, lab, dry)
                    args += ["--label", lab]
                url = gh(args, dry, mutate=True).strip()
                print("  " + (url or "(dry run: would create)"))
                m = re.search(r"/issues/(\d+)$", url)
                n = int(m.group(1)) if m else None
                if n and solo_class(solo) == "flake":
                    # The drafted entry's `issue` is this issue: fill it in.
                    body = issue_body(lane, job, kind, why, run, attempt, release, legs, solo, n)
                    gh(["issue", "edit", str(n), "--repo", repo, "--body", body], dry, mutate=True)
            if drill and n:
                gh(["issue", "close", str(n), "--repo", repo, "--reason", "not planned",
                    "--comment", "Drill issue (phase-596 W8): filed to show the action, and "
                    "closed by lane-triage as soon as it was filed."], dry, mutate=True)
                print(f"  closed drill issue #{n}")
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
    with defaults_in(globals()):
        return _self_test()


def _self_test():
    nv = lambda j: (j, "no-verdict", "Set up Zephyr")  # noqa: E731
    vd = lambda j: (j, "verdict", "just ci tier1 run")  # noqa: E731
    ok = lambda j: (j, "pass", "")  # noqa: E731
    rm = lane_jobs("run-matrix.yml")
    # The step runner's markers for a preflight that failed before any cell,
    # the shape nightly-triage's own self-test reads (issue 1754).
    PREFLIGHT_LOG = ("==> ci tier1 [1/3] check::tier-preconditions — started 06:30:00Z\n"
                     "<== ci tier1 [1/3] check::tier-preconditions — FAILED after 1m (at 06:31:00Z)\n")
    pf = ("preflight `check::tier-preconditions` failed before any cell (issue 1754) "
          "in: just build tier1")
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
        ("a matrix job's legs share its name prefix",
         job_group("book probe — zephyr", ["book probe", "ros-editions"]) == "book probe"),
        ("a job outside every matrix is its own group",
         job_group("next-stable (advisory — gates nothing)", ["book probe"])
         == "next-stable (advisory — gates nothing)"),
        ("a prefix matches only at a word boundary",
         job_group("book probes-extra", ["book probe"]) == "book probes-extra"),
        ("weekly's matrix prefixes come from its name templates",
         {"book probe", "ros-editions"} <= set(matrix_prefixes("weekly.yml"))),
        ("a matrix job named only by a value is never grouped",
         "" not in matrix_prefixes("nightly.yml")),
        ("weekly's 8 probe legs + next-stable are 2 issues, each leg listed",
         [(g[1], len(g[5] or [])) for g in issue_groups(
             [vd(f"book probe — p{i}") for i in range(8)] + [vd("next-stable")],
             "weekly", {}, ["book probe"])] == [("book probe", 8), ("next-stable", 0)]),
        ("a group is a verdict if any leg is, and its legs keep their own class",
         issue_groups([nv("book probe — a"), vd("book probe — b")], "weekly", {},
                      ["book probe"])[0][2:4] == ("verdict", "just ci tier1 run")),
        ("release-lane jobs are never grouped",
         [g[1] for g in issue_groups([vd("tier 1 (cells)")], "run-matrix", rm, ["tier 1"])]
         == ["tier 1 (cells)"]),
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
        # #5362/#5363: a compile-check fixture row stopped tier 1 and tier 2 in
        # their preflight, and both were filed as infra.
        ("a preflight red is filed as a likely defect, not infra",
         labels_for("no-verdict", pf) == labels_for("verdict")
         and "A-infra" not in labels_for("no-verdict", pf)),
        ("...and its issue says so, naming no infra class",
         "DEFECT" in issue_body("x", "j", "no-verdict", pf, {}, 1)
         and "class: **infra**" not in issue_body("x", "j", "no-verdict", pf, {}, 1)),
        ("a provisioning red is still infra",
         labels_for("no-verdict", "Set up Zephyr") == ["A-ci", "A-infra"]),
        ("the preflight why the classifier writes is the one this reads",
         preflight(*triage.reclassify_from_log("verdict", "just build tier1", PREFLIGHT_LOG))),
        # The shared classifier, so lane-triage and nightly-triage agree.
        ("classifier: a failed setup step is no-verdict",
         triage.classify({"conclusion": "failure", "steps": [
             {"name": "Set up Zephyr 3.7 workspace", "conclusion": "failure"}]})[0] == "no-verdict"),
        # #6223: the 12-11 tier-1 red, a disk refusal before any cell,
        # was filed "class: verdict". Its job shape, as the run reported it.
        ("classifier: a disk-room refusal before the cells is no-verdict, infra",
         triage.classify({"conclusion": "failure", "steps": [
             {"name": "Verify this runner's labels are true", "conclusion": "success"},
             {"name": "Check free disk against this lane's measured need",
              "conclusion": "failure"},
             {"name": "just build tier1", "conclusion": "skipped"},
             {"name": "just ci tier1 run", "conclusion": "skipped"}]})[0] == "no-verdict"
         and labels_for("no-verdict", "Check free disk against this lane's measured need")
         == ["A-ci", "A-infra"]),
        ("classifier: a failed test step is a verdict",
         triage.classify({"conclusion": "failure", "steps": [
             {"name": "just ci tier1 run", "conclusion": "failure"}]})[0] == "verdict"),
    ]
    # phase-596 W8: the solo re-run's report, as flake-triage.py writes it.
    import datetime
    flake_md = ("### Flake triage (solo re-run; the red verdict stands)\n\n"
                "| test | verdict | red | solo |\n| --- | --- | --- | --- |\n"
                "| `b` `t1` | **FLAKE** | 0.0 s | 0.5 s |\n\n```toml\n[[quarantined]]\n"
                'test = "t1"\nissue = "NNNN"\n```\n')
    defect_md = ("| test | verdict | red | solo |\n| --- | --- | --- | --- |\n"
                 "| `b` `t2` | **DEFECT** | 0.0 s | 0.0 s |\n")
    now = datetime.datetime(2026, 12, 5, 12, 0, tzinfo=datetime.timezone.utc)
    old_run = {"databaseId": 1, "updatedAt": "2026-12-05T09:00:00Z"}
    fresh_run = {"databaseId": 2, "updatedAt": "2026-12-05T11:50:00Z"}
    cases += [
        ("solo report: its verdict column is read", solo_verdicts(flake_md) == {"FLAKE": 1}),
        ("solo: every re-run test passed is a flake", solo_class([flake_md]) == "flake"),
        ("solo: any test failing solo too makes it a defect",
         solo_class([flake_md, defect_md]) == "defect"),
        ("solo: no report is no call", solo_class([]) == ""),
        ("a flake issue says FLAKE and carries the entry",
         "FLAKE by its solo re-run" in issue_body("x", "j", "verdict", "s", {}, 1, solo=[flake_md])
         and "[[quarantined]]" in issue_body("x", "j", "verdict", "s", {}, 1, solo=[flake_md])),
        ("the entry's issue is filled with the lane issue's number, as #N",
         'issue = "#5462"' in issue_body("x", "j", "verdict", "s", {}, 1, solo=[flake_md],
                                         number=5462)),
        ("W7's `#N` placeholder is filled the same way",
         fill_issue('issue = "#N"\n', 7) == 'issue = "#7"\n'
         and fill_issue('issue = "#5"\n', 7) == 'issue = "#5"\n'),
        ("a FLAKE is labelled C-flake, not C-bug",
         labels_for("verdict", "s", solo_class([flake_md])) == ["A-ci", "C-flake"]),
        ("a DEFECT stays C-bug",
         labels_for("verdict", "s", solo_class([flake_md, defect_md])) == ["A-ci", "C-bug"]),
        ("a verdict red with no solo report stays C-bug",
         labels_for("verdict", "s", solo_class([])) == ["A-ci", "C-bug"]),
        ("a flake call never relabels an infra red",
         labels_for("no-verdict", "Set up Zephyr", "flake") == ["A-ci", "A-infra"]),
        ("a defect issue says DEFECT and never asks for quarantine",
         "DEFECT by its solo re-run" in issue_body("x", "j", "verdict", "s", {}, 1,
                                                   solo=[defect_md])),
        ("reports are matched to a job, or to each leg of a matrix job",
         reports_for({"j": [flake_md]}, "j", None) == [flake_md]
         and reports_for({"g — a": [defect_md]}, "g", [("g — a", "verdict", "s")]) == [defect_md]),
        ("a drill is the drill workflow, dispatched, on drill/*",
         is_drill({"path": ".github/workflows/lane-triage-drill.yml", "event": "workflow_dispatch",
                   "head_branch": "drill/w8"})),
        ("the drill on main, or scheduled, is not triaged",
         not is_drill({"path": ".github/workflows/lane-triage-drill.yml",
                       "event": "workflow_dispatch", "head_branch": "main"})
         and not is_drill({"path": ".github/workflows/lane-triage-drill.yml",
                           "event": "schedule", "head_branch": "drill/x"})),
        ("a lane is never a drill",
         not is_drill({"path": ".github/workflows/nightly.yml", "event": "workflow_dispatch",
                       "head_branch": "drill/x"})),
        ("audit: a settled red with no issue is a gap", audit_gaps([old_run], set(), now) == [old_run]),
        ("audit: a red an issue names is not", audit_gaps([old_run], {"1"}, now) == []),
        ("audit: a red still inside its own triage window is not judged yet",
         audit_gaps([fresh_run], set(), now) == []),
        ("audit: the drill is never audited", "lane-triage drill" not in watched_workflows()),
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
    p.add_argument("--run-id")
    p.add_argument("--audit", type=int, metavar="HOURS",
                   help="list red scheduled runs of the last HOURS with no issue (W8 G3)")
    p.add_argument("--repo", default=repo_identity.api_slug())
    p.add_argument("--dry-run", action="store_true")
    a = p.parse_args(argv)
    if a.audit is not None:
        return audit_live(a.repo, a.audit)
    if not a.run_id or not re.fullmatch(r"\d+", a.run_id):
        raise SystemExit(f"--run-id {a.run_id!r} is not a run id")
    return run_live(a.repo, a.run_id, a.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
