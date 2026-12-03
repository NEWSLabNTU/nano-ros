#!/usr/bin/env python3
"""nightly-select — may tonight's nightly publish, and which commit (RFC-0148 D1).

A nightly publishes a commit only when BOTH of these passed at that commit:

  ci gate          `gate.yml`'s run on `merge_group` whose head is the commit:
                   the workflow whose `CI` aggregator is the required check the
                   queue merges on (the queue fast-forwards main to the batch it
                   tested, so main's commits carry that run). Not `queue.yml`:
                   that lane is not the required check and is routinely
                   cancelled on a batch that merged, so reading it published
                   nothing on a night whose gate was green.
  installed probe  `host-tests.yml`'s job `book probe — installed track`.

From `workflow_run` (host-tests completed on main) the commit is that run's
head and the probe verdict is that run's job. From `workflow_dispatch` the
commit is `--want-sha` (or main's tip), it must be on main, and the probe
verdict is the newest host-tests run at that commit.

Writes `go`, `sha` and `version` (`nightly-YYYY-MM-DD`, the UTC date the probe
run started, or today for a dispatch) to `--github-output`. A night that fails
either check writes `go=false` and exits 0: no publish is the designed outcome,
and the reason goes to the step summary, naming the run it read.

  nightly-select.py --repo O/R --event E [--run-id N --run-sha S --run-at T]
                    [--want-sha S] --github-output FILE
  nightly-select.py --self-test
  nightly-select.py --gate     self-test, then the tree: the names this reads exist
"""
import argparse
import datetime as dt
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WF = ROOT / ".github" / "workflows"

PROBE_JOB = "book probe — installed track"
GATE_WORKFLOW = "gate.yml"
PROBE_WORKFLOW = "host-tests.yml"


def gh(*args):
    out = subprocess.run(["gh", "api", *args], capture_output=True, text=True, timeout=120)
    if out.returncode != 0:
        raise SystemExit(f"::error::gh api {' '.join(args)} failed: {out.stderr.strip()}")
    return json.loads(out.stdout or "null")


def probe_verdict(jobs):
    """The installed-probe job's conclusion among a run's jobs, or None."""
    for j in jobs:
        if j.get("name") == PROBE_JOB:
            return j.get("conclusion")
    return None


def gate_verdict(runs):
    """True when any merge_group queue run at the commit succeeded."""
    return any(r.get("event") == "merge_group" and r.get("conclusion") == "success" for r in runs)


def decide(sha, probe, probe_where, gate_ok, gate_where):
    """(go, reason)."""
    if not sha:
        return False, "no commit to publish"
    if probe != "success":
        return False, f"the installed probe did not pass {sha[:10]} ({probe or 'no such job'}; {probe_where})"
    if not gate_ok:
        return False, f"no green merge-queue `ci gate` run at {sha[:10]} ({gate_where})"
    return True, f"{sha[:10]}: the installed probe ({probe_where}) and the queue's ci gate ({gate_where}) passed"


def version_for(when):
    return "nightly-" + when.strftime("%Y-%m-%d")


def run_jobs(repo, run_id):
    jobs = gh(f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100&filter=latest")
    return jobs.get("jobs", [])


def tree_problems(wf=WF):
    """The job name, workflows and publisher this reads by NAME must exist, or
    a rename makes every night read `no such job` and publish nothing, quietly.
    """
    import yaml
    out = []
    probe = yaml.safe_load((wf / PROBE_WORKFLOW).read_text()) or {}
    names = [j.get("name") for j in (probe.get("jobs") or {}).values() if isinstance(j, dict)]
    if PROBE_JOB not in names:
        out.append(f"{PROBE_WORKFLOW} has no job named `{PROBE_JOB}`")
    gate = yaml.safe_load((wf / GATE_WORKFLOW).read_text()) or {}
    on = gate.get("on") or gate.get(True) or {}
    if "merge_group" not in on:
        out.append(f"{GATE_WORKFLOW} no longer runs on merge_group")
    nightly = (wf / "release-nightly.yml").read_text()
    for needle in ("workflows: [host-tests]", "nightly-select.py", "publish-nightly.sh",
                   "rehearse: true", "publish: false"):
        if needle not in nightly:
            out.append(f"release-nightly.yml no longer has `{needle}`")
    if probe.get("name") != "host-tests":
        out.append(f"{PROBE_WORKFLOW} is no longer named host-tests (release-nightly.yml's trigger)")
    # The publisher's own refusal of a malformed version (exit 2), run dry.
    r = subprocess.run(["bash", str(ROOT / "scripts/release/publish-nightly.sh"),
                        "--version", "nightly-2026-1-3", "--sha", "x", "--notes", "/dev/null", "x"],
                       capture_output=True, text=True)
    if r.returncode != 2:
        out.append(f"publish-nightly.sh accepted a malformed version (exit {r.returncode})")
    return out


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if argv == ["--gate"]:
        if self_test() != 0:
            return 1
        bad = tree_problems()
        for b in bad:
            print(f"check-release-nightly: FAILED -- {b}", file=sys.stderr)
        if bad:
            return 1
        print("check-release-nightly: OK (selector self-test; the probe job, the queue's "
              "merge_group trigger and the publisher's refusal are where this reads them)")
        return 0
    p = argparse.ArgumentParser()
    p.add_argument("--repo", required=True)
    p.add_argument("--event", required=True)
    p.add_argument("--run-id", default="")
    p.add_argument("--run-sha", default="")
    p.add_argument("--run-at", default="")
    p.add_argument("--want-sha", default="")
    p.add_argument("--github-output", required=True)
    a = p.parse_args(argv)

    if a.event == "workflow_run":
        sha = a.run_sha
        when = dt.datetime.fromisoformat(a.run_at.replace("Z", "+00:00"))
        probe = probe_verdict(run_jobs(a.repo, a.run_id))
        probe_where = f"host-tests run {a.run_id}"
    else:
        sha = a.want_sha or gh(f"repos/{a.repo}/commits/main")["sha"]
        cmp = gh(f"repos/{a.repo}/compare/{sha}...main")
        if cmp.get("status") not in ("ahead", "identical"):
            raise SystemExit(f"::error::{sha} is not on main (compare status {cmp.get('status')})")
        sha = cmp["base_commit"]["sha"]
        when = dt.datetime.now(dt.timezone.utc)
        runs = gh(f"repos/{a.repo}/actions/workflows/{PROBE_WORKFLOW}/runs?head_sha={sha}&per_page=20")
        runs = sorted(runs.get("workflow_runs", []), key=lambda r: r["created_at"], reverse=True)
        probe, probe_where = None, f"no host-tests run at {sha[:10]}"
        for r in runs:
            v = probe_verdict(run_jobs(a.repo, r["id"]))
            if v is not None:
                probe, probe_where = v, f"host-tests run {r['id']}"
                break

    gate_runs = gh(f"repos/{a.repo}/actions/workflows/{GATE_WORKFLOW}/runs"
                   f"?head_sha={sha}&event=merge_group&per_page=20").get("workflow_runs", [])
    gate_ok = gate_verdict(gate_runs)
    gate_where = (f"queue runs {[r['id'] for r in gate_runs]}" if gate_runs
                  else f"no merge_group queue run at {sha[:10]}")

    go, reason = decide(sha, probe, probe_where, gate_ok, gate_where)
    version = version_for(when)
    with open(a.github_output, "a") as f:
        f.write(f"go={'true' if go else 'false'}\nsha={sha}\nversion={version}\n")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    line = (f"nightly {version}: publishing {reason}" if go
            else f"nightly {version}: NOT published -- {reason}")
    print(("" if go else "::notice::") + line)
    if summary:
        with open(summary, "a") as f:
            f.write(f"## {line}\n")
    return 0


def self_test():
    ok = "a" * 40
    cases = [
        ("both pass -> go", decide(ok, "success", "p", True, "g")[0] is True),
        ("a red probe -> no", decide(ok, "failure", "p", True, "g")[0] is False),
        ("a skipped probe -> no", decide(ok, "skipped", "p", True, "g")[0] is False),
        ("no probe job -> no, and says so", "no such job" in decide(ok, None, "p", True, "g")[1]),
        ("no green queue run -> no", decide(ok, "success", "p", False, "g")[0] is False),
        ("no commit -> no", decide("", "success", "p", True, "g")[0] is False),
        ("the probe job is found by name",
         probe_verdict([{"name": "x", "conclusion": "success"},
                        {"name": PROBE_JOB, "conclusion": "failure"}]) == "failure"),
        ("an absent probe job is None", probe_verdict([{"name": "x", "conclusion": "success"}]) is None),
        ("a green push run is not the queue's gate",
         gate_verdict([{"event": "push", "conclusion": "success"}]) is False),
        ("one green merge_group run is enough",
         gate_verdict([{"event": "merge_group", "conclusion": "failure"},
                       {"event": "merge_group", "conclusion": "success"}]) is True),
        ("the version is the UTC date",
         version_for(dt.datetime(2026, 12, 3, 3, 0, tzinfo=dt.timezone.utc)) == "nightly-2026-12-03"),
    ]
    failed = [n for n, good in cases if not good]
    if failed:
        print("nightly-select: SELFTEST FAILED -- " + "; ".join(failed), file=sys.stderr)
        return 1
    print(f"nightly-select: selftest OK ({len(cases)} cases)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
