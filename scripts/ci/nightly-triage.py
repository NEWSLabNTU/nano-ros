#!/usr/bin/env python3
"""Did the nightly REPORT, or did it merely go red? — issue 0878.

A red cell answers one of two completely different questions, and today they are
the same colour:

  * the lane RAN and the code is broken           -> a verdict
  * the lane never ran and could not have         -> no verdict

Only the first is information. The second is a lane with no signal capacity, and
a regression that lands while a lane is in that state is invisible: it looks
exactly like yesterday's failure. That is not hypothetical — issue 0876 (a conf
change that made the Zephyr C talker unbuildable) sat undetected while the
nightly's own `zephyr 3.7 / c/talker` cell reported `failure` both before and
after it landed, because all 21 Zephyr cells were failing in `just zephyr setup`
on a missing Python package.

phase-395 built exactly this distinction for the merge queue — `queue-triage`'s
INFRA vs MINE. This is the same question one lane over, and the signal is
cheaper here because a job's failing STEP says which kind it is directly.

A cell that has been red for several consecutive runs is called out separately.
"Still red" and "newly red" are indistinguishable in the run list, and the
difference is the whole point: a standing red is a lane to repair, a new red is
a change to fix.

This never gates. It reports. A tool that could block the nightly on its own
opinion of the nightly is a worse failure mode than the one it describes.

Usage::

    nightly-triage.py                 # triage the most recent nightly
    nightly-triage.py --runs 5        # ...and flag cells red across 5 runs
    nightly-triage.py --selftest
"""

import argparse
import collections
import json
import os
import subprocess
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(
    os.path.abspath(__file__))), "lib"))
import lane_step_markers  # noqa: E402  (issue 1754 — shared with lane-stage.py)

REPO = os.environ.get("NROS_QUEUE_REPO", "NEWSLabNTU/nano-ros")

# A step whose failure means the lane never reached the thing it tests. Matched
# case-insensitively as substrings against the step name, because the names are
# prose ("Set up Zephyr 3.7 workspace", "Reclaim disk before build").
#
# Deliberately a list of PREPARATION verbs rather than a list of known steps: a
# new provisioning step added next month should classify correctly without
# anyone remembering this file. The cost of that choice is stated in
# `classify`: a genuine build step whose name happens to contain one of these
# words would be misfiled, so the match is anchored to the step's ROLE words
# rather than to anything that could appear mid-sentence.
INFRA_MARKERS = (
    "set up", "setup", "provision", "install", "checkout", "cache",
    "reclaim disk", "register", "fetch", "unblock", "log in", "login",
    "free disk", "apt", "rustup", "submodule",
    # A cache step leads with its verb (`Restore CLI build cache`), and the
    # object it names is a build: issue 6223's class (`first_role`).
    "restore", "save",
    # The lane's disk-room preflight (`Check free disk against this lane's
    # measured need`, issue 6223). Its leading word is `check`, so it needs a
    # phrase that STARTS where the verdict word does and is longer.
    "check free disk",
    # A host asserting it is what its labels claim. `runner-doctor.sh` exits 1
    # when the label lies, BEFORE the lane runs a thing — the textbook
    # no-verdict, and the one this tool was scoring as a real failure.
    "labels", "doctor",
)

# A step whose failure IS the verdict the lane exists to produce.
VERDICT_MARKERS = ("build", "test", "e2e", "check", "clippy", "run", "lint")


def first_role(low):
    """'verdict' | 'infra' | None: the role of the earliest marker in a
    lower-cased step name, by WORD BOUNDARIES (a substring `run` inside
    `runner` once made a label check a verdict). Earliest start wins, then the
    longer phrase, then VERDICT."""
    best = None
    for role, markers in (("verdict", VERDICT_MARKERS), ("infra", INFRA_MARKERS)):
        for m in markers:
            hit = re.search(rf"\b{re.escape(m)}\b", low)
            if hit is None:
                continue
            key = (hit.start(), -len(m), 0 if role == "verdict" else 1)
            if best is None or key < best[0]:
                best = (key, role)
    return best[1] if best else None


def classify(job):
    """('pass'|'verdict'|'no-verdict'|'cancelled', reason) for one job dict.

    `job` is {name, conclusion, steps: [{name, conclusion}]} — the shape
    `gh run view --json jobs` returns.
    """
    concl = job.get("conclusion")
    if concl == "success":
        return "pass", ""
    if concl in ("skipped", None):
        return "skipped", ""
    if concl == "cancelled":
        return "cancelled", ""

    failed = [s for s in job.get("steps", []) if s.get("conclusion") == "failure"]
    if not failed:
        # Red with no failed step: the runner or the container died. Nothing
        # was tested, so it is a no-verdict — and saying so is the point.
        return "no-verdict", "job failed with no failing step (runner/container)"

    step = failed[0].get("name", "") or ""
    low = step.lower()

    # WORD BOUNDARIES, not substrings. The comment above these lists says they
    # are chosen "rather than to anything that could appear mid-sentence", and
    # `in` broke that promise on the very first real case: `run` matched inside
    # `Verify this RUNner's labels are true`, so a host failing its own label
    # check — nothing built, nothing tested — was reported as a verdict failure.
    # This tool exists to separate exactly those two, so a substring hit here is
    # not a cosmetic bug: it makes the tool answer the opposite of its purpose.
    # A step's ROLE is its LEADING marker (issue 6223). "VERDICT wins ties" read
    # a verdict word ANYWHERE in the name, so a preparation step that names
    # what it prepares FOR was filed as a verdict: `Check free disk against
    # this lane's measured need` (a disk refusal before any cell, filed as
    # "class: verdict"), `Reclaim disk before the fixture build`, `Restore CLI
    # build cache`, `Provision and build each touched row`. The earliest marker
    # wins; at the same position the longer phrase wins (`check free disk`
    # over `check`), and VERDICT still wins an exact tie, so a step that names
    # the thing under test first (`Build nros CLI`, `just check
    # pristine-checkout`) stays a verdict.
    role = first_role(low)
    if role == "verdict":
        return "verdict", step
    if role == "infra":
        return "no-verdict", step
    # Unmatched defaults to VERDICT on purpose: under-reporting a real failure
    # is worse than over-reporting one, and an unrecognised step name is a
    # reason to look, not to dismiss.
    return "verdict", step


# The one failure a step NAME cannot classify: a build step that never answered.
# `scripts/build/make-stall-watchdog.py` prints this when a jobserver make sat
# idle with no child (issue 1403), and exits 75 — the step is a "Build …" step,
# so by name it is a verdict, and by fact nothing was built or refuted. Only the
# log knows, so for a failed verdict job the log is read for exactly this line.
NO_VERDICT_LOG_MARKERS = (
    ("NO VERDICT: jobserver stall", "jobserver stall (issue 1403)"),
)


# The `why` of a no-verdict whose lane stopped in its PREFLIGHT (issue 1754).
# A preflight runs this repository's own code (the fixture build, the gates)
# before any cell, so a red there is no verdict about the cells and still very
# often a defect on main: #5362/#5363 were a compile-check fixture row that no
# longer built. `is_preflight` is how a reader tells it apart from a red in
# provisioning or a dead runner, which IS infra.
PREFLIGHT_WHY = "preflight `"


def is_preflight(why):
    return (why or "").startswith(PREFLIGHT_WHY)


def reclassify_from_log(kind, why, log_text):
    """Demote a name-classified verdict to no-verdict when its log says so."""
    if kind != "verdict" or not log_text:
        return kind, why
    for marker, label in NO_VERDICT_LOG_MARKERS:
        if marker in log_text:
            return "no-verdict", f"{label} in: {why}"
    # issue 1754 — `just ci matrix-nightly` is one step whose first inner step
    # is the `check::default` preflight; a red there ran no cell. The step
    # runner's own markers say so positively (same parser as lane-stage.py).
    inner = lane_step_markers.reached_cells(log_text)
    if inner.cells_ran is False:
        return ("no-verdict",
                f"{PREFLIGHT_WHY}{inner.failed_step}` failed before any cell "
                f"(issue 1754) in: {why}")
    return kind, why


def failed_log(job):
    """The failed-step log of one job, or '' (gh unavailable / no id)."""
    jid = job.get("databaseId")
    if not jid:
        return ""
    try:
        out = subprocess.run(["gh", "run", "view", "--repo", REPO, "--job", str(jid),
                              "--log-failed"], capture_output=True, text=True, timeout=180)
    except (OSError, subprocess.TimeoutExpired):
        return ""
    return out.stdout if out.returncode == 0 else ""


def summarise(jobs, logs=None, verdicts=None):
    """Counts + the no-verdict list, for one run.

    `verdicts`, when given, collects (job, step) for each VERDICT failure, so
    the report names the red cells and not only their count.
    """
    kinds = collections.Counter()
    no_verdict = []
    for j in jobs:
        kind, why = classify(j)
        if logs is not None and kind == "verdict":
            kind, why = reclassify_from_log(kind, why, logs(j))
        kinds[kind] += 1
        if kind == "no-verdict":
            no_verdict.append((j.get("name", "?"), why))
        if kind == "verdict" and verdicts is not None:
            verdicts.append((j.get("name", "?"), why))
    return kinds, no_verdict


def standing_reds(per_job_history):
    """Jobs red on every run that SCHEDULED them, with at least two such runs.

    A `skipped` entry is a run that did not schedule the job, which says
    nothing about it either way, so it is dropped rather than read as green.
    nightly.yml had two crons (05:00 and 07:00) until phase-559 W4b, and some
    jobs ran on one only: the `px4 sitl` job was 07:00-only, so with the
    skips counted its history
    read `verdict/skipped/verdict` and three red scheduled runs in a row were
    never reported (phase-542 W5). `cancelled` stays in and breaks a streak:
    a cancelled run produced no evidence that the job is still red.
    """
    out = {}
    for name, hist in per_job_history.items():
        ran = [k for k in hist if k != "skipped"]
        if len(ran) >= 2 and all(k in ("verdict", "no-verdict") for k in ran):
            out[name] = ran
    return out


def gh_json(args):
    try:
        out = subprocess.run(["gh"] + args, capture_output=True, text=True, timeout=180)
    except (OSError, subprocess.TimeoutExpired) as exc:
        print(f"[WARN] gh failed: {exc}", file=sys.stderr)
        return None
    if out.returncode != 0:
        print(f"[WARN] gh exited {out.returncode}: {out.stderr.strip()[:200]}", file=sys.stderr)
        return None
    try:
        return json.loads(out.stdout)
    except json.JSONDecodeError:
        return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=3,
                    help="how many recent nightly runs to scan for standing reds")
    ap.add_argument("--workflow", default="nightly.yml")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()

    if args.selftest:
        return selftest(verbose=True)
    selftest()

    runs = gh_json(["run", "list", "--repo", REPO, "--workflow", args.workflow,
                    "--limit", str(args.runs), "--json", "databaseId,createdAt,conclusion,headBranch"])
    if not runs:
        print("no nightly runs found (or `gh` unavailable) — nothing to triage")
        return 0

    per_job_history = collections.defaultdict(list)
    for i, run in enumerate(runs):
        data = gh_json(["run", "view", str(run["databaseId"]), "--repo", REPO, "--json", "jobs"])
        jobs = (data or {}).get("jobs", [])
        for j in jobs:
            per_job_history[j.get("name", "?")].append(classify(j)[0])
        if i == 0:
            verdicts = []
            kinds, no_verdict = summarise(jobs, logs=failed_log, verdicts=verdicts)
            print(f"== nightly {run['createdAt'][:16]} — {len(jobs)} job(s) ==\n")
            print(f"  passed        {kinds['pass']}")
            print(f"  VERDICT fail  {kinds['verdict']}     <- real failures; fix the code")
            print(f"  NO VERDICT    {kinds['no-verdict']}     <- the lane never ran; fix the lane")
            print(f"  skipped       {kinds['skipped']}")
            if kinds["cancelled"]:
                print(f"  cancelled     {kinds['cancelled']}")
            if verdicts:
                print("\n  cells with a VERDICT failure:")
                for name, step in verdicts:
                    print(f"    {name[:40]:<40} failed at: {step}")
            if no_verdict:
                print("\n  cells that produced NO VERDICT:")
                by_step = collections.Counter(w for _, w in no_verdict)
                for step, n in by_step.most_common():
                    print(f"    {n:>3}x  failed at: {step}")
                # A handful of distinct steps across many cells still means one
                # fault — the Zephyr matrix stops at "Set up Zephyr 3.7" or
                # "…4.4" depending on the cell's line, which is two names for
                # one missing package.
                if len(by_step) <= 3 and kinds["no-verdict"] >= 3:
                    print(f"\n  {kinds['no-verdict']} cells stopped at {len(by_step)} distinct step(s).\n"
                          "  That is one infrastructure fault, not N broken cells — and while\n"
                          "  it stands, none of these cells can report a regression.")

    # phase-567 W6 — the latest run's red jobs name their suspects: the commits
    # merged since each one's last green run (scripts/ci/lane_suspects.py).
    # The newest COMPLETED run on main; a branch dispatch is not main's state.
    done = next((r for r in runs if r.get("conclusion") and r.get("headBranch") == "main"), None)
    if done and done.get("conclusion") == "failure":
        print()
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        import lane_suspects
        print("\n".join(lane_suspects.suspects(args.workflow, done["databaseId"])))
        # Issue #6418: a fix merged after the red's head is invisible to the
        # suspects (green..red); name what merged since that touches the red.
        print()
        print("\n".join(lane_suspects.staleness(done["databaseId"])))

    print()
    standing = standing_reds(per_job_history)
    if standing:
        print(f"== red on every scanned run that scheduled it ({len(runs)} scanned): "
              f"{len(standing)} cell(s) ==\n")
        for n, h in sorted(standing.items())[:20]:
            print(f"  {n[:58]:<58} {'/'.join(h)}")
        print("\n  A cell red for every run in the window is not reporting. Whatever\n"
              "  lands in it next is invisible — 'still red' and 'newly red' look the\n"
              "  same in the run list, which is how issue 0876 rode in.")
    else:
        print(f"== no cell is red across all {len(runs)} scanned run(s) ==")
    return 0


def selftest(verbose=False):
    """Prove the classifier can distinguish the two kinds. Runs every invocation."""
    ok = fail = 0

    def chk(desc, cond):
        nonlocal ok, fail
        if verbose or not cond:
            print(f"  {'ok   ' if cond else 'FAIL '} {desc}")
        ok += 1 if cond else 0
        fail += 0 if cond else 1

    def job(concl, *steps):
        return {"name": "cell", "conclusion": concl,
                "steps": [{"name": n, "conclusion": c} for n, c in steps]}

    chk("a green job passes",
        classify(job("success", ("Build", "success")))[0] == "pass")
    # The exact shape of issue 0878.
    chk("failure in `Set up Zephyr 3.7 workspace` is NO VERDICT",
        classify(job("failure", ("Checkout", "success"),
                     ("Set up Zephyr 3.7 workspace", "failure")))[0] == "no-verdict")
    chk("failure in a build step IS a verdict",
        classify(job("failure", ("Set up Zephyr 3.7 workspace", "success"),
                     ("Build zephyr/c/talker (zenoh) on 3.7", "failure")))[0] == "verdict")
    chk("failure in a test step IS a verdict",
        classify(job("failure", ("Test / e2e (nuttx)", "failure")))[0] == "verdict")
    chk("a red job with NO failing step is a no-verdict, not a silent pass",
        classify(job("failure"))[0] == "no-verdict")
    chk("`Build nros CLI` is a verdict even though it also provisions",
        classify(job("failure", ("Build nros CLI from packages/cli/", "failure")))[0] == "verdict")
    chk("`Reclaim disk before build` is NO VERDICT despite containing 'build'",
        classify(job("failure", ("Reclaim disk before Zephyr setup", "failure")))[0] == "no-verdict")
    chk("skipped is neither",
        classify(job("skipped"))[0] == "skipped")
    chk("cancelled is not counted as a verdict",
        classify(job("cancelled"))[0] == "cancelled")
    # The FIRST failing step is the one that matters: later steps fail because
    # the first did.
    chk("the FIRST failing step decides, not the last",
        classify(job("failure", ("Set up Zephyr workspace", "failure"),
                     ("Build zephyr/c/talker", "failure")))[0] == "no-verdict")

    # The case that motivated word boundaries — phase-413 W2. `run` matched
    # inside `runner`, so a host failing its own label check scored as a real
    # failure. Measured: this step is the ONLY failing step in every
    # `run-matrix` run to date and in the tier-2 nightly job.
    chk("`Verify this runner's labels are true` is NO VERDICT (not `run` in `runner`)",
        classify(job("failure", ("Verify this runner's labels are true", "failure")))[0]
        == "no-verdict")
    # The sharp one: this step has an INFRA marker ("set up") and the letters
    # `run` inside `runner`. Under substring matching the VERDICT list hit
    # first and won the tie, so an infra step was reported as a real failure.
    chk("an infra step containing `runner` is not stolen by the `run` marker",
        classify(job("failure", ("Set up the runner workspace", "failure")))[0]
        == "no-verdict")
    # Issue 6223: a preparation step that names what it prepares for is
    # classified by its LEADING marker, not by a verdict word later on.
    for name, want in (
        ("Check free disk against this lane's measured need", "no-verdict"),
        ("Reclaim disk before the fixture build", "no-verdict"),
        ("Restore CLI build cache (compile tier)", "no-verdict"),
        ("Save lane-coords build cache", "no-verdict"),
        ("Provision and build each touched row", "no-verdict"),
        ("Fetch submodule history for check-submodule-pins", "no-verdict"),
        ("Unblock the rustup clippy-preview conflict", "no-verdict"),
        ("Set up what the fixture rows build against (just setup xrce)", "no-verdict"),
        ("just check pristine-checkout (daily / manual)", "verdict"),
        ("just check submodule-commits-reachable", "verdict"),
        ("Build-tree gate: zephyr-workspace-foreign-checkout (issue 1832)", "verdict"),
    ):
        chk(f"{name!r} is {want} (leading role)",
            classify(job("failure", (name, "failure")))[0] == want)
    chk("`run` as its own word is still a verdict",
        classify(job("failure", ("just ci run matrix", "failure")))[0] == "verdict")
    # KNOWN LIMITATION, asserted so it is a decision and not a surprise: this
    # classifies by step NAME, so a `Test / e2e` step that failed with "0 ran,
    # 9 skipped" still reads as a verdict. Only the log knows the difference,
    # and `check-skip-budget` is what prints it ("ERROR: 9 skip(s) and NOT ONE
    # test actually ran"). Do not "fix" this by demoting test steps — that
    # would hide real failures to catch a reporting nuance.
    chk("a Test step is a verdict even when its failure was all-skips (see note)",
        classify(job("failure", ("Test / e2e (threadx_linux)", "failure")))[0] == "verdict")

    kinds, nv = summarise([
        job("failure", ("Set up Zephyr 3.7 workspace", "failure")),
        job("failure", ("Set up Zephyr 4.4 workspace", "failure")),
        job("success", ("Build", "success")),
    ])
    chk("summarise counts both kinds separately",
        kinds["no-verdict"] == 2 and kinds["pass"] == 1 and len(nv) == 2)

    # Issue 1403 — a watchdog-killed build step is a "Build" step by name.
    stalled = job("failure", ("Build fixtures", "failure"))
    chk("a jobserver-stall log demotes a Build verdict to NO VERDICT",
        reclassify_from_log(*classify(stalled),
                            "x\nNO VERDICT: jobserver stall — /b/l/d.txt\n")[0] == "no-verdict")
    chk("a Build failure whose log lacks the marker stays a verdict",
        reclassify_from_log(*classify(stalled), "error[E0308]: mismatched types")[0]
        == "verdict")
    chk("the log is never read to PROMOTE a no-verdict",
        reclassify_from_log("no-verdict", "Set up", "NO VERDICT: jobserver stall")[0]
        == "no-verdict")
    kinds, _nv = summarise([stalled], logs=lambda j: "NO VERDICT: jobserver stall — p")
    chk("summarise applies the log demotion", kinds["no-verdict"] == 1 and kinds["verdict"] == 0)

    # issue 1754 — `just ci matrix-nightly` runs `check::default` before any
    # cell. These are the step runner's markers as run 37685900447 printed them
    # (tier 2's twin of this lane): the preflight FAILED, no cell started.
    nightly = job("failure", ("just ci matrix-nightly", "failure"))
    pre_log = ("t\tUNKNOWN STEP\t2026-10-07T21:51:44Z ==> ci tier2-nightly [1/5] "
               "check::default — started 21:51:44Z\n"
               "t\tUNKNOWN STEP\t2026-10-07T21:53:57Z <== ci tier2-nightly [1/5] "
               "check::default — FAILED after 2m13s (at 21:53:57Z)\n")
    chk("`just ci matrix-nightly` by NAME alone is a verdict (the 1754 defect)",
        classify(nightly)[0] == "verdict")
    got = reclassify_from_log(*classify(nightly), pre_log)
    chk("...a preflight-only red in its log is NO VERDICT, naming the step",
        got[0] == "no-verdict" and "check::default" in got[1])
    chk("...and its reason reads as a PREFLIGHT red (lane-triage files it as a defect)",
        is_preflight(got[1]) and not is_preflight("Set up Zephyr 3.7 workspace"))
    cell_log = pre_log.replace("FAILED", "ok") + (
        "==> ci tier2-nightly [3/5] test-all — started 22:00:00Z\n"
        "<== ci tier2-nightly [3/5] test-all — FAILED after 9m00s (at 22:09:00Z)\n")
    chk("...and a red `test-all` stays a verdict",
        reclassify_from_log(*classify(nightly), cell_log)[0] == "verdict")

    # phase-542 W5 -- a job one cron does not schedule is `skipped` there; the
    # streak is over the runs that DID schedule it.
    chk("a 07:00-only job red on each of its runs is a standing red",
        "px4 sitl" in standing_reds({"px4 sitl": ["verdict", "skipped", "verdict", "skipped"]}))
    chk("...and one run alone is not a streak",
        standing_reds({"px4 sitl": ["verdict", "skipped", "skipped"]}) == {})
    chk("a green scheduled run breaks the streak",
        standing_reds({"px4 sitl": ["verdict", "skipped", "pass"]}) == {})
    chk("a cancelled run breaks the streak",
        standing_reds({"px4 sitl": ["verdict", "cancelled", "verdict"]}) == {})
    reds = []
    summarise([job("failure", ("Build SITL and run the PX4 cells", "failure"))], verdicts=reds)
    chk("a VERDICT failure is named, with its step",
        reds == [("cell", "Build SITL and run the PX4 cells")])

    if verbose:
        print(f"\n{ok} passed, {fail} failed")
    if fail:
        print("nightly-triage self-test: FAILED", file=sys.stderr)
        raise SystemExit(1)
    return 0


if __name__ == "__main__":
    sys.exit(main())
