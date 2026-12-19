#!/usr/bin/env python3
"""Every gate lane runs somewhere, provisioned by its own claims (phase-565 W4).

A lane is a scope (`.config/gate-lanes.toml` `[lane.<name>]`), and a job runs
one by setting `NROS_GATE_SCOPE: <name>`. Three things are held here:

  1. every declared lane is the `NROS_GATE_SCOPE` of at least one workflow job,
     or names the LOCAL place it runs (`local = "..."`: `dev` is a worktree,
     `pristine` a step of `just ci gate`). A lane nothing runs is vocabulary
     with no subject, which is what `[lane.queue]` was until W4 deleted it;
  2. every job that sets a scope either runs the lane provisioner (the
     `provision-gate-lane` action, which runs the lane's claims through
     scripts/lib/claim-provision.sh) or says, in `NROS_GATE_PROVISIONED_BY`,
     what provides its claims instead;
  3. every `NROS_GATE_SCOPE` (a workflow's, or a script's or recipe's literal
     `NROS_GATE_SCOPE=<name>`) names a declared lane;
  4. every tier a job-run lane declares is RUN by one of its jobs (GitHub
     #7180). A lane's `tiers` decide which gates are in its scope, but the
     harness verb a job calls filters by tier: `just check build` runs
     `test(/^build::/)` and nothing else. `[lane.build]` declared `fast` too
     while its one job ran `check build` alone, so `hosted-cxx-opt-in` (a fast
     gate needing `arm-gcc`, which only that lane claims) was in scope there and
     ran nowhere, and rules 1-3 all held. The tiers a job runs are DERIVED: the
     `just` recipes its `run:` lines reach (dependencies, body calls, `steps=(…)`
     arrays), and of those the ones whose body calls `scripts/build/gate-lane.sh`,
     with the tier read off their own `test(/^<tier>::/)` filter (none = every
     tier, as `just check lane` does).

Run with --self-test for the negative controls (they also run first on the
normal path).
"""

import re
import subprocess
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import lane_provision  # noqa: E402  the one reader of gate-lanes.toml

ACTION = "./.github/actions/provision-gate-lane"
LITERAL = re.compile(r"\bNROS_GATE_SCOPE=([A-Za-z0-9_-]+)")
HARNESS = "gate-lane.sh"
TIER_FILTER = re.compile(r"test\(/\^([A-Za-z0-9_-]+)::/\)")
ALL_TIERS = "*"


def _lane_contracts():
    """check-lane-contracts.py as a module: its justfile parser and its call
    resolution (`just check build` is ONE edge, to `check::build`) are the ones
    the tier rules already trust, so rule 4 walks the same graph."""
    import importlib.util
    spec = importlib.util.spec_from_file_location(
        "check_lane_contracts", ROOT / "scripts" / "check-lane-contracts.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _code_lines(body):
    return [ln for ln in body if not ln.strip().startswith("#")]


def harness_tiers(recipes):
    """{recipe: tiers} for every recipe whose body runs the gate harness. The
    tiers are the recipe's own `test(/^<tier>::/)` filters; a harness call with
    no filter runs every tier of its lane."""
    out = {}
    for name, r in recipes.items():
        code = "\n".join(_code_lines(r["body"]))
        if HARNESS in code:
            out[name] = set(TIER_FILTER.findall(code)) or {ALL_TIERS}
    return out


def tiers_reached(recipes, roots, harness, calls):
    """The tiers the recipes reachable from `roots` run through the harness.
    `calls(line, recipes)` resolves the `just` calls on one body line."""
    seen, stack = set(), list(roots)
    while stack:
        r = stack.pop()
        if r in seen or r not in recipes:
            continue
        seen.add(r)
        rec = recipes[r]
        stack.extend(rec["deps"])
        code = _code_lines(rec["body"])
        for m in STEPS.finditer("\n".join(code)):
            stack.extend(m.group(1).split())
        for line in code:
            stack.extend(calls(line, recipes))
    out = set()
    for r in seen & harness.keys():
        out |= harness[r]
    return out


STEPS = re.compile(r"^\s*steps=\(\s*([^)]*?)\s*\)\s*$", re.M)


def job_run_lines(job):
    """Every line of every `run:` block of one job."""
    return [ln for s in (job.get("steps") or []) for ln in str(s.get("run") or "").splitlines()]


def scope_tiers(workflows, recipes, harness, calls):
    """{scope: tiers some job with that scope runs}."""
    out = {}
    for _wf, doc in workflows:
        for _name, job in ((doc or {}).get("jobs") or {}).items():
            scope = (job.get("env") or {}).get("NROS_GATE_SCOPE")
            for s in job.get("steps") or []:
                scope = scope or (s.get("env") or {}).get("NROS_GATE_SCOPE")
            if not scope:
                continue
            roots = [r for ln in job_run_lines(job) for r in calls(ln, recipes)]
            out.setdefault(str(scope), set()).update(tiers_reached(recipes, roots, harness, calls))
    return out


def scoped_jobs(workflows):
    """(workflow, job, scope, provisioned, reason) for every job that sets a
    scope, at the job's or a step's `env`."""
    out = []
    for wf, doc in workflows:
        for name, job in ((doc or {}).get("jobs") or {}).items():
            env = job.get("env") or {}
            steps = job.get("steps") or []
            scope = env.get("NROS_GATE_SCOPE")
            for s in steps:
                scope = scope or (s.get("env") or {}).get("NROS_GATE_SCOPE")
            if not scope:
                continue
            provisioned = any((s.get("uses") or "").rstrip("/") == ACTION for s in steps)
            reason = env.get("NROS_GATE_PROVISIONED_BY") or ""
            out.append((wf, name, str(scope), provisioned, str(reason).strip()))
    return out


def problems(lanes, jobs, literals, run_tiers=None):
    """lanes: name -> lane table; jobs: scoped_jobs(); literals: (file, scope);
    run_tiers: scope_tiers() (rule 4; None skips it)."""
    out = []
    run = {scope for _, _, scope, _, _ in jobs}
    for name, decl in sorted(lanes.items()):
        if name not in run and not str(decl.get("local", "")).strip():
            out.append(f"lane `{name}` is the NROS_GATE_SCOPE of no job and names no `local` "
                       "place it runs: run it in a job, say where it runs, or delete it")
    for wf, job, scope, provisioned, reason in jobs:
        if scope not in lanes:
            out.append(f"{wf} job `{job}`: NROS_GATE_SCOPE `{scope}` is not a declared lane")
        elif not provisioned and not reason:
            out.append(f"{wf} job `{job}` runs lane `{scope}` without the provision-gate-lane "
                       "action and without NROS_GATE_PROVISIONED_BY saying what provides its claims")
    for f, scope in literals:
        if scope not in lanes:
            out.append(f"{f}: NROS_GATE_SCOPE={scope} is not a declared lane")
    for name, decl in sorted(lanes.items()):
        if run_tiers is None or name not in run:
            continue
        ran = run_tiers.get(name, set())
        if ALL_TIERS in ran:
            continue
        for tier in decl.get("tiers") or []:
            if tier not in ran:
                out.append(
                    f"lane `{name}` declares tier `{tier}`, and no job with NROS_GATE_SCOPE "
                    f"`{name}` runs it (its jobs run: {', '.join(sorted(ran)) or 'no tier'}). "
                    f"A gate in scope only through this tier runs nowhere: drop `{tier}` from "
                    f"the lane's `tiers`, or run it in one of the lane's jobs")
    return out


def self_test():
    bad = 0

    def case(desc, got, want_refused):
        nonlocal bad
        ok = bool(got) == want_refused
        print(f"  {'ok  ' if ok else 'FAIL'} {desc}: {'refused' if got else 'accepted'}")
        bad += not ok

    lanes = {"fast": {}, "runner": {}, "dev": {"local": "a worktree"}}
    good = [("gate.yml", "fast", "fast", True, ""), ("rm.yml", "t2", "runner", False, "just setup tier2")]
    case("every lane run, every job provisioned or explained", problems(lanes, good, []), False)
    # Negative controls: the three shapes W4 exists for.
    case("negative control: a lane no job runs and no local place names",
         problems({**lanes, "queue": {}}, good, []), True)
    case("negative control: a job with neither the action nor a reason",
         problems(lanes, good + [("x.yml", "j", "runner", False, "")], []), True)
    case("negative control: a job naming an undeclared lane",
         problems(lanes, good + [("x.yml", "j", "nope", True, "")], []), True)
    case("negative control: a script literal naming an undeclared lane",
         problems(lanes, good, [("s.sh", "queue")]), True)
    doc = {"jobs": {"a": {"env": {"NROS_GATE_SCOPE": "fast"},
                          "steps": [{"uses": ACTION}]},
                    "b": {"steps": [{"env": {"NROS_GATE_SCOPE": "runner"}}]}}}
    got = scoped_jobs([("w.yml", doc)])
    case("a step-level scope is found, and the action counts as provisioning",
         [] if got == [("w.yml", "a", "fast", True, ""), ("w.yml", "b", "runner", False, "")] else ["x"],
         False)
    # Rule 4 (GitHub #7180): a declared tier no job of the lane runs.
    two = {"build": {"tiers": ["fast", "build"]}}
    bjob = [("h.yml", "check-build", "build", True, "")]
    case("rule 4: every declared tier run",
         problems(two, bjob, [], {"build": {"fast", "build"}}), False)
    case("negative control: a lane declaring `fast` whose one job runs `check build` alone",
         problems(two, bjob, [], {"build": {"build"}}), True)
    case("rule 4: a filterless harness call runs every tier",
         problems(two, bjob, [], {"build": {ALL_TIERS}}), False)
    case("rule 4: a local lane no job runs is not asked",
         problems({"dev": {"tiers": ["fast"], "local": "a worktree"}}, [], [], {}), False)
    lc = _lane_contracts()
    recipes = {
        "check::fast": {"deps": [], "body": [
            "    bash scripts/build/gate-lane.sh \"$scope\" -E 'test(/^fast::/)'"]},
        "check::build": {"deps": [], "body": [
            "    filter='test(/^build::/)'",
            "    bash scripts/build/gate-lane.sh \"$scope\" -E \"$filter\""]},
        "check::lane": {"deps": [], "body": ["    @bash scripts/build/gate-lane.sh \"$@\""]},
        "check::talks": {"deps": [], "body": ["    # the same installer `gate-lane.sh` uses"]},
        "wrap": {"deps": ["helper"], "body": [
            "    # just check build", "    steps=(check::cli-fresh other)"]},
        "helper": {"deps": [], "body": ["    just check fast"]},
        "other": {"deps": [], "body": ["    echo just check lane ci"]},
    }
    harness = harness_tiers(recipes)
    case("the tier is read off each harness verb's own filter",
         [] if harness == {"check::fast": {"fast"}, "check::build": {"build"},
                           "check::lane": {ALL_TIERS}} else [harness], False)
    got = tiers_reached(recipes, ["wrap"], harness, lc.embedded_just_calls)
    case("a dependency's call is reached; a commented or echoed call is not",
         [] if got == {"fast"} else [got], False)
    wf = [("w.yml", {"jobs": {"j": {"env": {"NROS_GATE_SCOPE": "build"},
                                    "steps": [{"run": "source ./activate.sh\njust check build"}]}}})]
    got = scope_tiers(wf, recipes, harness, lc.embedded_just_calls)
    case("`just check build` in a run block is ONE call, to `check::build`",
         [] if got == {"build": {"build"}} else [got], False)
    if bad:
        print("check-gate-lane-jobs self-test: FAILED", file=sys.stderr)
        return 1
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    import contextlib
    import io
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = self_test()
    if rc:
        sys.stderr.write(buf.getvalue())
        return 1
    lanes = lane_provision.load().get("lane", {})
    wfs = []
    for p in sorted((ROOT / ".github" / "workflows").glob("*.yml")):
        wfs.append((p.name, yaml.safe_load(p.read_text())))
    files = subprocess.run(["git", "ls-files", "-z", "*.sh", "*.just", "justfile", "*.py"],
                           cwd=ROOT, capture_output=True, check=True).stdout.decode().split("\0")
    literals = []
    for f in filter(None, files):
        if f == "scripts/check/check-gate-lane-jobs.py":
            continue
        try:
            text = (ROOT / f).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        literals += [(f, m) for m in LITERAL.findall(text)]
    lc = _lane_contracts()
    recipes = lc.parse_justfile()
    harness = harness_tiers(recipes)
    if not {"check::fast", "check::build"} <= harness.keys():
        print("check-gate-lane-jobs: FAILED -- found no harness call in `check::fast` and "
              "`check::build`, so rule 4 would hold over nothing", file=sys.stderr)
        return 1
    run_tiers = scope_tiers(wfs, recipes, harness, lc.embedded_just_calls)
    found = problems(lanes, scoped_jobs(wfs), literals, run_tiers)
    if found:
        print("check-gate-lane-jobs: FAILED (phase-565 W4)", file=sys.stderr)
        for p in found:
            print("  " + p, file=sys.stderr)
        return 1
    jobs = scoped_jobs(wfs)
    print(f"check-gate-lane-jobs: OK ({len(lanes)} lanes, {len(jobs)} scoped jobs, each lane run "
          "somewhere and each job provisioned or explained; every declared tier of a job-run "
          f"lane is run: {'; '.join(f'{k} {sorted(v)}' for k, v in sorted(run_tiers.items()))})")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
