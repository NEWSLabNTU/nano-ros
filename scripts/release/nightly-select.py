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

Writes `go`, `sha` and `version` to `--github-output`. The version is
`nightly-YYYY-MM-DD` (the UTC date the probe run started, or today for a
dispatch) for the date's first nightly, and `nightly-YYYY-MM-DD.N` for the N-th
when earlier tags of that date name other commits (GitHub #7258). A commit
that an existing tag of the date already names is that nightly's re-run: no
new number, and `already=true`. A night that fails either check writes
`go=false` and exits 0: no publish is the designed outcome, and the reason
goes to the step summary, naming the run it read.

  nightly-select.py --repo O/R --event E [--run-id N --run-sha S --run-at T]
                    [--want-sha S] --github-output FILE
  nightly-select.py --watch --repo O/R --go G --reason R --publish-result X --run-url U
                    a night that published nothing, or a newest nightly older than
                    STALE_DAYS, is filed as one issue (lane-triage.py's helpers) and
                    the job goes red -- a no-publish used to be only a `::notice`,
                    and days of nothing went unseen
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
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
import gh_retry  # noqa: E402  issue 3102: a GitHub 5xx is retried, a 4xx never
import nightly_version  # noqa: E402  GitHub #7258: the one parser of a nightly version

ROOT = Path(__file__).resolve().parents[2]
WF = ROOT / ".github" / "workflows"

PROBE_JOB = "book probe — installed track"
GATE_WORKFLOW = "gate.yml"
# The job whose verdict is the required `CI` context; GATE_WORKFLOW must define it.
GATE_JOB = "CI"
PROBE_WORKFLOW = "host-tests.yml"
# A newest dated nightly older than this many days is a missed nightly even if
# tonight's selector said go (a run that never fired says nothing at all).
STALE_DAYS = 2
NIGHTLY_TAG_PREFIX = "nros-nightly-"
MISSED_TITLE = "Missed nightly: release-nightly published nothing"


def gh(*args):
    out = gh_retry.run(["api", *args], timeout=120)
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
    """True when any merge_group `gate.yml` run at the commit succeeded."""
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


def choose(date, named, sha):
    """Which nightly of `date` this run is. `named` maps each existing dated
    tag's counter (1 for the bare date) to the commit it names.

    Returns `(n, already, note)`:
      * a tag of the date already names `sha`: that tag's `n`, already=True.
        It is a re-run (#5474: a re-run of one host-tests job re-fired this
        workflow at the night's own commit), and it mints no new number.
      * otherwise the next free counter (1 when the date has no nightly yet),
        already=False. A tag is never moved (#6402), so a later commit on the
        same date gets its own tag, `nightly-YYYY-MM-DD.N` (GitHub #7258),
        rather than being refused until the next date.
    `note` says which, naming the tags it read."""
    for n in sorted(named):
        if named[n] == sha:
            t = nightly_version.tag(date, n)
            return n, True, f"{t} already names {sha[:10]}: this nightly is published (a re-run, #5474)"
    n = max(named) + 1 if named else 1
    if not named:
        return n, False, None
    taken = ", ".join(f"{nightly_version.tag(date, k)} at {named[k][:10]}" for k in sorted(named))
    return n, False, f"nightly {n} of {date} ({taken})"


def date_tags(repo, date, run=gh_retry.run):
    """`{n: commit}` for every dated tag of `date` on the remote (#7258)."""
    prefix = nightly_version.tag(date)
    out = run(["api", f"repos/{repo}/git/matching-refs/tags/{prefix}"], timeout=120)
    if out.returncode != 0:
        raise SystemExit(f"::error::gh api git/matching-refs/tags/{prefix} failed: {out.stderr.strip()}")
    named = {}
    for ref in json.loads(out.stdout or "[]"):
        t = ref.get("ref", "").removeprefix("refs/tags/")
        k = nightly_version.parse_tag(t)
        # `matching-refs` is a PREFIX match: `…-12-1` would also return
        # `…-12-19`. Only a tag of exactly this date counts.
        if k is None or k[0] != date:
            continue
        named[k[1]] = tag_commit(repo, t, run=run)
    return named


def tag_commit(repo, tag, run=gh_retry.run):
    """The commit `tag` names on the remote, or None when there is no such
    tag. An annotated tag is followed to its commit."""
    out = run(["api", f"repos/{repo}/git/ref/tags/{tag}"], timeout=120)
    if out.returncode != 0:
        if "HTTP 404" in out.stderr:
            return None
        raise SystemExit(f"::error::gh api git/ref/tags/{tag} failed: {out.stderr.strip()}")
    obj = json.loads(out.stdout)["object"]
    if obj.get("type") == "tag":
        obj = gh(f"repos/{repo}/git/tags/{obj['sha']}")["object"]
    return obj.get("sha")


def newest_nightly_date(tags):
    """The date of the newest dated nightly among release tags, or None. A
    counter (`nros-nightly-YYYY-MM-DD.N`) is the same date; the rolling
    `nros-nightly` tag carries no date and is not counted."""
    dated = [k[0] for t in tags if (k := nightly_version.parse_tag(t)) is not None]
    return max(dated) if dated else None


def missed(go, reason, publish_result, newest, today, select_result="success",
           staleness_only=False, already=False):
    """The reasons this night counts as missed; empty when it published and the
    newest nightly is fresh. `*_result` are the jobs' results. `staleness_only`
    is the daily schedule's check, which ran no night of its own: it catches a
    host-tests that stopped running, so release-nightly never fired at all."""
    out = []
    if staleness_only:
        pass
    elif select_result != "success":
        out.append(f"the selector job itself ended `{select_result}` (read its log)")
    elif already:
        pass  # this night's nightly already carries this commit (#5474)
    elif go != "true":
        out.append(f"the selector refused: {reason or '(no reason recorded)'}")
    elif publish_result != "success":
        out.append(f"the selector said go ({reason}), but build/publish ended `{publish_result}`")
    if newest is None:
        out.append("no dated nightly (`nros-nightly-YYYY-MM-DD`) has ever been published")
    elif (today - newest).days > STALE_DAYS:
        out.append(f"the newest nightly is {NIGHTLY_TAG_PREFIX}{newest}, "
                   f"{(today - newest).days} days old (limit {STALE_DAYS})")
    return out


def missed_body(problems, run_url):
    return "\n".join([
        "A night of `release-nightly.yml` published no nightly (RFC-0148 D1; filed by its "
        "`watch` job through `scripts/ci/lane-triage.py`'s helpers).",
        "",
        f"- run: {run_url}",
        *[f"- {p}" for p in problems],
        "",
        "Read the selector's reason above first: a refusal names the run it read. "
        "A later missed night is added here as a comment, not as a new issue; close this "
        "once a nightly publishes.",
    ])


def watch(a):
    tags = [r.get("tag_name", "") for r in gh(f"repos/{a.repo}/releases?per_page=100")]
    today = dt.datetime.now(dt.timezone.utc).date()
    problems = missed(a.go, a.reason, a.publish_result, newest_nightly_date(tags), today,
                      a.select_result, a.staleness_only, a.already == "true")
    if not problems:
        print("nightly watch: published, and the newest nightly is fresh")
        return 0
    for pr in problems:
        print(f"::error::missed nightly -- {pr}")
    lt = _lane_triage()
    body = missed_body(problems, a.run_url)
    n = lt.open_issue_number(a.repo, MISSED_TITLE)
    if n:
        lt.gh(["issue", "comment", str(n), "--repo", a.repo, "--body", body], False, mutate=True)
        print(f"nightly watch: commented on #{n}")
    else:
        out = lt.gh(["issue", "create", "--repo", a.repo, "--title", MISSED_TITLE, "--body", body,
                     "--label", "A-ci", "--label", "A-infra"], False, mutate=True)
        print("nightly watch: filed " + out.strip())
    return 1


def _lane_triage():
    import importlib.util
    spec = importlib.util.spec_from_file_location("lane_triage", ROOT / "scripts/ci/lane-triage.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def version_for(when, n=1):
    """The version of the `n`-th nightly of `when`'s UTC date."""
    return nightly_version.version(when.astimezone(dt.timezone.utc).date(), n)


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
    gate_names = [j.get("name") for j in (gate.get("jobs") or {}).values() if isinstance(j, dict)]
    if GATE_JOB not in gate_names:
        out.append(f"{GATE_WORKFLOW} has no job named `{GATE_JOB}` -- the required context "
                   "this reads as the queue's verdict lives elsewhere now")
    nightly = (wf / "release-nightly.yml").read_text()
    for needle in ("workflows: [host-tests]", "nightly-select.py", "publish-nightly.sh",
                   "rehearse: true", "publish: false", "nightly-select.py --watch",
                   "reason: ${{ steps.verdict.outputs.reason }}", "--staleness-only",
                   "arm64_hosted: true", '--arches "x86_64 arm64"'):
        if needle not in nightly:
            out.append(f"release-nightly.yml no longer has `{needle}`")
    # #5474: the publish job runs MAIN's scripts (the tree this workflow file is
    # in). Checking out the nightly's commit ran an older publish-nightly.sh
    # under main's newer arguments and refused the night.
    pub = ((yaml.safe_load(nightly) or {}).get("jobs") or {}).get("publish") or {}
    for st in pub.get("steps") or []:
        if str(st.get("uses", "")).startswith("actions/checkout") and \
                "outputs.sha" in str((st.get("with") or {}).get("ref", "")):
            out.append("release-nightly.yml's publish job checks out the nightly's commit; its "
                       "scripts must be main's, and the commit read with `git show` (#5474)")
    for needle in ("--already \"$ALREADY\"", "already: ${{ steps.verdict.outputs.already }}"):
        if needle not in nightly:
            out.append(f"release-nightly.yml no longer has `{needle}` (#5474)")
    if probe.get("name") != "host-tests":
        out.append(f"{PROBE_WORKFLOW} is no longer named host-tests (release-nightly.yml's trigger)")
    # The publisher's own refusal of a malformed version (exit 2), run dry.
    r = subprocess.run(["bash", str(ROOT / "scripts/release/publish-nightly.sh"),
                        "--version", "nightly-2026-1-3", "--sha", "x", "--notes", "/dev/null", "x"],
                       capture_output=True, text=True)
    if r.returncode != 2:
        out.append(f"publish-nightly.sh accepted a malformed version (exit {r.returncode})")
    # The arch rule, both directions, on a dry run (nothing is published):
    # one arch missing refuses, both present goes through.
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        for f in ("notes.md", "nros-linux-x86_64.tar.zst", "nros-linux-arm64.tar.zst"):
            (d / f).write_text("x\n")
        env = {**os.environ, "NROS_NIGHTLY_DRY_RUN": "1", "GITHUB_REPOSITORY": "o/r"}
        base = ["bash", str(ROOT / "scripts/release/publish-nightly.sh"), "--version",
                "nightly-2026-12-04", "--sha", "a" * 40, "--notes", str(d / "notes.md"),
                "--arches", "x86_64 arm64"]
        r = subprocess.run(base + [str(d / "nros-linux-x86_64.tar.zst")],
                           capture_output=True, text=True, env=env)
        if r.returncode != 2 or "nros-linux-arm64" not in r.stderr:
            out.append(f"publish-nightly.sh published without its arm64 asset (exit {r.returncode})")
        r = subprocess.run(base + [str(d / "nros-linux-x86_64.tar.zst"),
                                   str(d / "nros-linux-arm64.tar.zst")],
                           capture_output=True, text=True, env=env)
        if r.returncode != 0:
            out.append(f"publish-nightly.sh refused both arches (exit {r.returncode}): {r.stderr.strip()[:200]}")
        # #7258: a counter version publishes; `.1` (never written) and `.02` do not.
        for v, want in (("nightly-2026-12-04.2", 0), ("nightly-2026-12-04.10", 0),
                        ("nightly-2026-12-04.1", 2), ("nightly-2026-12-04.02", 2)):
            cmd = list(base)
            cmd[cmd.index("--version") + 1] = v
            r = subprocess.run(cmd + [str(d / "nros-linux-x86_64.tar.zst"),
                                      str(d / "nros-linux-arm64.tar.zst")],
                               capture_output=True, text=True, env=env)
            if r.returncode != want:
                out.append(f"publish-nightly.sh --version {v}: exit {r.returncode}, want {want}")
            elif want == 0 and f"nros-{v}" not in r.stdout:
                out.append(f"publish-nightly.sh --version {v} did not create the tag nros-{v}")
        out.extend(_same_date_problems(d, base[:-2]))
        out.extend(_rolling_problems(d, base[:-2]))
    return out


# #6402: a dated tag whose release already exists names one commit. A same-date
# run at that commit replaces the assets; at any other commit it is refused
# before anything is uploaded (dated or rolling), so tag and assets can never
# name different commits. Driven through the real, non-dry path with a stub
# `gh` on PATH that records every call.
_STUB_GH = """#!/usr/bin/env bash
echo "$*" >> "$STUB_LOG"
case "$1 $2" in
  "release view")
    if [ "$3" = nros-nightly ] && [ -n "${STUB_ROLLING:-}" ]; then
      echo "$STUB_ROLLING"; exit 0
    fi
    [ "$3" = "$STUB_TAG" ] && exit 0; exit 1 ;;
  "api repos/o/r/git/ref/tags/$STUB_TAG")
    printf '{"object":{"type":"commit","sha":"%s"}}\n' "$STUB_SHA"; exit 0 ;;
  "api repos/o/r/git/ref/tags/"*) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
esac
exit 0
"""


def _same_date_problems(d, base):
    out = []
    stub = d / "stub-bin"
    stub.mkdir()
    (stub / "gh").write_text(_STUB_GH)
    (stub / "gh").chmod(0o755)
    assets = [str(d / "nros-linux-x86_64.tar.zst"), str(d / "nros-linux-arm64.tar.zst")]
    for case, tagged, want_rc in (("same commit", "a" * 40, 0), ("other commit", "b" * 40, 2)):
        log = d / f"gh-{want_rc}.log"
        env = {**os.environ, "GITHUB_REPOSITORY": "o/r", "PATH": f"{stub}:{os.environ['PATH']}",
               "STUB_LOG": str(log), "STUB_TAG": "nros-nightly-2026-12-04", "STUB_SHA": tagged}
        env.pop("NROS_NIGHTLY_DRY_RUN", None)
        r = subprocess.run(base + ["--arches", "x86_64 arm64"] + assets,
                           capture_output=True, text=True, env=env)
        calls = log.read_text().splitlines() if log.exists() else []
        writes = [c for c in calls if c.startswith(("release upload", "release create",
                                                     "release edit", "api -X PATCH"))]
        if r.returncode != want_rc:
            out.append(f"publish-nightly.sh, same-date re-run at the {case}: exit {r.returncode}, "
                       f"want {want_rc}: {r.stderr.strip()[:200]}")
        elif want_rc == 0 and not any(c.startswith("release upload nros-nightly-2026-12-04")
                                      for c in writes):
            out.append("publish-nightly.sh, same-date re-run at the same commit: the dated "
                       "assets were not replaced")
        elif want_rc == 2 and (writes or tagged not in r.stderr or "a" * 40 not in r.stderr):
            out.append("publish-nightly.sh, same-date re-run at another commit: it wrote "
                       f"{writes or 'nothing'} or did not name both commits (#6402)")
    return out


# #7258: the rolling `nros-nightly` never moves back. publish-nightly.sh reads
# the version it names from its title and refuses an older one before uploading
# anything; the same version (a re-run) and a newer one go through.
def _rolling_problems(d, base):
    out = []
    stub = d / "stub-bin"
    assets = [str(d / "nros-linux-x86_64.tar.zst"), str(d / "nros-linux-arm64.tar.zst")]
    for i, (rolling, want_rc, what) in enumerate((
            ("nros nightly (nightly-2026-12-04.2)", 2, "names a later counter of the same date"),
            ("nros nightly (nightly-2026-12-05)", 2, "names a later date"),
            ("nros nightly (nightly-2026-12-04)", 0, "names this same version (a re-run)"),
            ("nros nightly (nightly-2026-12-03.9)", 0, "names an older nightly"),
            ("nros nightly", 2, "has a title naming no version"))):
        log = d / f"gh-rolling-{i}.log"
        env = {**os.environ, "GITHUB_REPOSITORY": "o/r", "PATH": f"{stub}:{os.environ['PATH']}",
               "STUB_LOG": str(log), "STUB_TAG": "nros-nightly-2026-12-04", "STUB_SHA": "a" * 40,
               "STUB_ROLLING": rolling}
        env.pop("NROS_NIGHTLY_DRY_RUN", None)
        r = subprocess.run(base + ["--arches", "x86_64 arm64"] + assets,
                           capture_output=True, text=True, env=env)
        calls = log.read_text().splitlines() if log.exists() else []
        writes = [c for c in calls if c.startswith(("release upload", "release create",
                                                     "release edit", "api -X PATCH"))]
        moved = any(c.startswith("api -X PATCH repos/o/r/git/refs/tags/nros-nightly") for c in writes)
        if r.returncode != want_rc:
            out.append(f"publish-nightly.sh when the rolling tag {what}: exit {r.returncode}, "
                       f"want {want_rc}: {r.stderr.strip()[:200]}")
        elif want_rc == 2 and writes:
            out.append(f"publish-nightly.sh when the rolling tag {what}: refused, but only after "
                       f"writing {writes}")
        elif want_rc == 0 and not moved:
            out.append(f"publish-nightly.sh when the rolling tag {what}: it did not move the "
                       "rolling tag")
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
        print("check-release-nightly: OK (selector self-test; the probe job, the required `CI` "
              "job and its merge_group trigger and the publisher's refusal are where this reads them)")
        return 0
    if argv[:1] == ["--tag-commit"]:
        # The ONE reader of a dated tag's commit (#6415): publish-nightly.sh
        # asks here rather than spelling its own `gh api`, so the selector and
        # the publisher cannot disagree about which commit a tag names.
        # Prints the commit, or nothing when the tag does not exist.
        if len(argv) != 3:
            print("usage: nightly-select.py --tag-commit <owner/repo> <tag>", file=sys.stderr)
            return 2
        print(tag_commit(argv[1], argv[2]) or "")
        return 0
    if argv[:1] == ["--watch"]:
        w = argparse.ArgumentParser()
        w.add_argument("--watch", action="store_true")
        w.add_argument("--repo", required=True)
        w.add_argument("--go", default="")
        w.add_argument("--reason", default="")
        w.add_argument("--publish-result", default="")
        w.add_argument("--select-result", default="success")
        w.add_argument("--staleness-only", action="store_true")
        w.add_argument("--run-url", default="")
        w.add_argument("--already", default="")
        return watch(w.parse_args(argv))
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
    gate_where = (f"merge_group gate runs {[r['id'] for r in gate_runs]}" if gate_runs
                  else f"no merge_group gate run at {sha[:10]}")

    go, reason = decide(sha, probe, probe_where, gate_ok, gate_where)
    version = version_for(when)
    already = False
    if go:
        n, already, note = choose(when.astimezone(dt.timezone.utc).date(),
                                  date_tags(a.repo, when.astimezone(dt.timezone.utc).date()), sha)
        version = version_for(when, n)
        if already:
            go, reason = False, note
        elif note:
            reason = f"{reason}; {note}"
    with open(a.github_output, "a") as f:
        f.write(f"go={'true' if go else 'false'}\nsha={sha}\nversion={version}\n"
                f"already={'true' if already else 'false'}\n"
                f"reason={' '.join(reason.split())}\n")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    line = (f"nightly {version}: publishing {reason}" if go
            else f"nightly {version}: NOT published -- {reason}")
    print(("" if go else "::notice::") + line)
    if summary:
        with open(summary, "a") as f:
            f.write(f"## {line}\n")
    return 0


def _raises(fn):
    try:
        fn()
    except SystemExit:
        return True
    return False


def _stub_refs(tags):
    """A `run` for date_tags: `matching-refs` lists `tags` (a prefix match, as
    GitHub's is), and each `git/ref/tags/<t>` names its commit."""
    def run(args, timeout=None):
        url = args[1]
        if "/git/matching-refs/tags/" in url:
            pre = url.split("/git/matching-refs/tags/", 1)[1]
            refs = [{"ref": f"refs/tags/{t}"} for t in sorted(tags) if t.startswith(pre)]
            return subprocess.CompletedProcess(args, 0, json.dumps(refs), "")
        t = url.split("/git/ref/tags/", 1)[1]
        if t not in tags:
            return subprocess.CompletedProcess(args, 1, "", "gh: Not Found (HTTP 404)")
        return subprocess.CompletedProcess(
            args, 0, json.dumps({"object": {"type": "commit", "sha": tags[t]}}), "")
    return run


def self_test():
    ok = "a" * 40
    D = dt.date(2026, 12, 19)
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
        ("a refused night is missed, and says the selector's reason",
         any("no green merge-queue" in m for m in
             missed("false", "no green merge-queue `ci gate` run at x", "skipped",
                    dt.date(2026, 12, 3), dt.date(2026, 12, 3)))),
        ("a crashed selector is missed, not silent",
         any("ended `failure`" in m for m in
             missed("", "", "skipped", dt.date(2026, 12, 3), dt.date(2026, 12, 3), "failure"))),
        ("a go night whose publish failed is missed",
         missed("true", "r", "failure", dt.date(2026, 12, 3), dt.date(2026, 12, 3)) != []),
        # GitHub #7258: more than one nightly per UTC date, each tag one commit.
        ("the date's first nightly is the bare date", choose(D, {}, ok)[:2] == (1, False)),
        ("a second commit on the date gets .2, naming the tag it read",
         (lambda r: r[:2] == (2, False) and "b" * 10 in r[2])(choose(D, {1: "b" * 40}, ok))),
        ("a re-run at the first commit is that tag, already, and mints no .3",
         (lambda r: r[:2] == (1, True) and "#5474" in r[2])(choose(D, {1: ok, 2: "b" * 40}, ok))),
        ("a re-run at the .2 commit is .2",
         choose(D, {1: "b" * 40, 2: ok}, ok)[:2] == (2, True)),
        ("the next number follows the highest, not the count",
         choose(D, {1: "b" * 40, 3: "c" * 40}, ok)[:2] == (4, False)),
        ("a re-run (already) is not a missed night",
         missed("false", choose(D, {1: ok}, ok)[2], "skipped", D, D, already=True) == []),
        ("date_tags keeps only this date's tags and reads each commit",
         date_tags("o/r", D, run=_stub_refs({
             "nros-nightly-2026-12-19": ok, "nros-nightly-2026-12-19.2": "b" * 40,
             "nros-nightly-2026-12-190": "c" * 40, "nros-nightly-2026-12-19.x": "d" * 40}))
         == {1: ok, 2: "b" * 40}),
        ("date_tags of a date with none is empty", date_tags("o/r", D, run=_stub_refs({})) == {}),
        ("a tag that does not exist is None (HTTP 404)",
         tag_commit("o/r", "t", run=lambda a, timeout=None: subprocess.CompletedProcess(
             a, 1, "", "gh: Not Found (HTTP 404)")) is None),
        ("a lightweight tag gives its commit",
         tag_commit("o/r", "t", run=lambda a, timeout=None: subprocess.CompletedProcess(
             a, 0, json.dumps({"object": {"type": "commit", "sha": ok}}), "")) == ok),
        ("another error that merely mentions 404 is not read as no tag",
         _raises(lambda: tag_commit("o/r", "t", run=lambda a, timeout=None:
                                    subprocess.CompletedProcess(
                                        a, 1, "", "HTTP 403: rate limit (request 404)")))),
        ("an already-published night is not missed (#5474)",
         missed("false", "already", "skipped", dt.date(2026, 12, 4), dt.date(2026, 12, 4),
                already=True) == []),
        ("an already-published night still reports a stale newest nightly",
         any("days old" in m for m in
             missed("false", "already", "skipped", dt.date(2026, 11, 30),
                    dt.date(2026, 12, 4), already=True))),
        ("a published night with a fresh nightly is not missed",
         missed("true", "r", "success", dt.date(2026, 12, 3), dt.date(2026, 12, 4)) == []),
        ("a published night still reports a stale newest nightly",
         any("days old" in m for m in
             missed("true", "r", "success", dt.date(2026, 11, 30), dt.date(2026, 12, 4)))),
        ("the daily staleness check ignores the night's jobs",
         missed("", "", "skipped", dt.date(2026, 12, 3), dt.date(2026, 12, 4), "skipped",
                staleness_only=True) == []),
        ("the daily staleness check catches nights that never fired",
         any("days old" in m for m in missed("", "", "skipped", dt.date(2026, 11, 28),
                                              dt.date(2026, 12, 4), "skipped",
                                              staleness_only=True))),
        ("no nightly ever is missed",
         any("ever been published" in m for m in missed("true", "r", "success", None,
                                                        dt.date(2026, 12, 4)))),
        ("the newest dated tag wins; the rolling tag and others are ignored",
         newest_nightly_date(["nros-nightly", "nros-0.6.0-nros11", "nros-nightly-2026-12-01",
                              "nros-nightly-2026-12-03", "nros-nightly-bad"])
         == dt.date(2026, 12, 3)),
        ("a counter's date is its date (#7258)",
         newest_nightly_date(["nros-nightly-2026-12-02", "nros-nightly-2026-12-03.4"])
         == dt.date(2026, 12, 3)),
        ("the missed issue body carries the reason",
         "no green merge-queue" in missed_body(["the selector refused: no green merge-queue"], "u")),
        ("the version is the UTC date",
         version_for(dt.datetime(2026, 12, 3, 3, 0, tzinfo=dt.timezone.utc)) == "nightly-2026-12-03"),
        ("the N-th version carries .N (#7258)",
         version_for(dt.datetime(2026, 12, 3, 3, 0, tzinfo=dt.timezone.utc), 2)
         == "nightly-2026-12-03.2"),
        ("the version's date is UTC, not the run's offset",
         version_for(dt.datetime(2026, 12, 4, 1, 0, tzinfo=dt.timezone(dt.timedelta(hours=8))))
         == "nightly-2026-12-03"),
    ]
    cases += [(f"nightly_version: {n}", False) for n in nightly_version.self_test()]
    failed = [n for n, good in cases if not good]
    if failed:
        print("nightly-select: SELFTEST FAILED -- " + "; ".join(failed), file=sys.stderr)
        return 1
    print(f"nightly-select: selftest OK ({len(cases)} cases)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
