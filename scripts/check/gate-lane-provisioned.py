#!/usr/bin/env python3
"""A CI job that runs a gate lane provides what that lane claims (issue 2382).

`.config/gate-lanes.toml` declares, per lane, the capabilities its gates may
assume, and the lane preflight refuses a host that lacks one. Some claims are
the image's (cmake, a compiler, ROS); four must be FETCHED by the job itself:
`submodules`, `git-history`, `zephyr-tree` and `arm-gcc` (issue 2413). `scripts/ci/provision-gate-lane.sh
<lane>` fetches them, from the lane's own declaration.

Issue 2382 is what happens without this rule: the `build` lane claimed
submodules and history, the hosted jobs that run it (gate.yml's build-tier
shards, host-tests' tier-1 gates) fetched neither, and from phase-543 W5/W6
every one of them stopped in the preflight with no gate run, for three nights,
while every check on the pull requests stayed green.

So: a job that sets `NROS_GATE_SCOPE: <lane>` (on the job or on a step), where
the lane claims a fetched capability, runs `provision-gate-lane.sh <lane>` in
a step before the first step that runs the lane.

And a job that runs a gate BY NAME (`just check <gate>`, no lane) provides the
submodules that gate reads, before the step that runs it (GitHub #7074). The
lane rule above never saw such a job: `check / cpp lanes` ran `cpp-runtime` by
name on merge_group only, the recipe read the new Eigen submodule, nothing
fetched it, and the PR's own CI never runs that job, so the PR merged green
into the queue and was ejected there. A gate declares the need
(`[group('needs:submodules')]`); WHICH submodules it reads is the
`[[provision.submodule]]` rows whose `reads` names it. A step provides a row by
running the lane provisioner for a lane whose tiers the row meets, by
`lane_provision.py submodules --read-by <gate>` (the table's own answer), or by
a literal `git submodule update` naming its path. A gate that needs submodules
and that no row names is a problem too: the table cannot say what it reads.

Buildless, milliseconds. The self-test runs on the normal path.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

import yaml

try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib

REPO = Path(__file__).resolve().parents[2]
FETCHED = {"submodules", "git-history", "zephyr-tree", "arm-gcc"}


def fetched_claims(lanes: dict, lane: str) -> set[str] | None:
    decl = lanes.get(lane)
    if decl is None:
        return None
    return FETCHED & set(decl.get("claims", []))


PROVISION_ACTION = "./.github/actions/provision-gate-lane"

sys.path.insert(0, str(REPO / "scripts" / "lib"))
import lane_provision  # noqa: E402


def recipe_needs() -> dict[str, set[str]]:
    """`needs:<capability>` groups of every recipe in the `check` module."""
    import json
    import subprocess
    dump = json.loads(subprocess.run(["just", "--dump", "--dump-format", "json"], cwd=REPO,
                                     capture_output=True, text=True, check=True).stdout)
    out = {}
    for name, r in dump["modules"]["check"]["recipes"].items():
        groups = [a["group"] for a in r.get("attributes", []) if isinstance(a, dict) and "group" in a]
        out[name] = {g[len("needs:"):] for g in groups if g.startswith("needs:")}
    return out


def _local_action_runs(uses: str) -> str:
    """The `run:` text of a LOCAL composite action (`./.github/actions/<x>`), so
    a fetch inside one (setup-nros-cli fetches play_launch) counts for the job
    that uses it. A remote action, or none, is empty."""
    if not uses.startswith("./.github/actions/"):
        return ""
    path = REPO / uses[2:] / "action.yml"
    if not path.is_file():
        return ""
    doc = yaml.safe_load(path.read_text()) or {}
    return "\n".join(st.get("run") or "" for st in (doc.get("runs") or {}).get("steps") or [])


def _row_paths_read_by(rows, gate):
    return {r["path"] for r in rows if lane_provision.names_gate(r["reads"], gate)}


def check_by_name(name: str, wf: dict, lanes: dict, rows: list, needs: dict) -> list[str]:
    problems = []
    known = {r["path"] for r in rows}
    for job_id, job in (wf.get("jobs") or {}).items():
        provided: set[str] = set()
        for step in job.get("steps") or []:
            run = (step.get("run") or "") + "\n" + _local_action_runs(str(step.get("uses", "")))
            run = run.replace("\\\n", " ")
            lanes_here = [m.group(1) for m in
                          re.finditer(r"provision-gate-lane\.sh\s+([A-Za-z0-9_-]+)", run)]
            if str(step.get("uses", "")) == PROVISION_ACTION:
                lanes_here.append(str((step.get("with") or {}).get("lane", "")))
            for ln in lanes_here:
                tiers = set((lanes.get(ln) or {}).get("tiers", []))
                provided |= {r["path"] for r in rows if tiers & set(r["tiers"])}
            for m in re.finditer(r"lane_provision\.py\s+submodules\s+--read-by((?:\s+[a-z0-9-]+)+)", run):
                for g in m.group(1).split():
                    provided |= _row_paths_read_by(rows, g)
            for m in re.finditer(r"git submodule update\b([^\n]*)", run):
                provided |= known & set(m.group(1).split())
            for m in re.finditer(r"just check ([a-z0-9][a-z0-9-]*)", run):
                gate = m.group(1)
                if "submodules" not in needs.get(gate, set()):
                    continue
                want = _row_paths_read_by(rows, gate)
                if not want:
                    problems.append(
                        f"  {name} job `{job_id}`: runs `{gate}`, which needs submodules, and no "
                        "[[provision.submodule]] row's `reads` names it, so nothing can say which")
                    continue
                missing = sorted(want - provided)
                if missing:
                    problems.append(
                        f"  {name} job `{job_id}`: runs `{gate}` by name, which reads "
                        f"{', '.join(missing)}, with no step before it providing "
                        f"{'that' if len(missing) == 1 else 'them'} (GitHub #7074). Add "
                        f"`python3 scripts/lib/lane_provision.py submodules --read-by {gate}` "
                        "and fetch what it prints, or run a lane provisioner whose tiers cover it")
    return problems


def check_workflow(name: str, wf: dict, lanes: dict) -> list[str]:
    problems = []
    for job_id, job in (wf.get("jobs") or {}).items():
        steps = job.get("steps") or []
        job_lane = (job.get("env") or {}).get("NROS_GATE_SCOPE")
        provided: set[str] = set()
        first_use: dict[str, int] = {}
        for i, step in enumerate(steps):
            run = step.get("run") or ""
            for m in re.finditer(r"provision-gate-lane\.sh\s+([A-Za-z0-9_-]+)", run):
                provided.add(m.group(1))
            # The composite that wraps the script (`.github/actions/provision-gate-lane`).
            if str(step.get("uses", "")) == PROVISION_ACTION:
                lane_in = (step.get("with") or {}).get("lane")
                if lane_in:
                    provided.add(str(lane_in))
            lane = (step.get("env") or {}).get("NROS_GATE_SCOPE")
            if lane and lane not in first_use:
                first_use[lane] = i
                # A step-level lane must be provided by a step BEFORE it.
                if lane not in provided:
                    first_use[lane] = -1 - i  # mark: used before provided
        if job_lane:
            first_use.setdefault(job_lane, 0)
        for lane, at in first_use.items():
            claims = fetched_claims(lanes, lane)
            if claims is None:
                problems.append(f"  {name} job `{job_id}`: NROS_GATE_SCOPE `{lane}` is no "
                                "[lane.*] in .config/gate-lanes.toml")
                continue
            if not claims:
                continue
            step_level_unprovided = at < 0
            job_level_unprovided = lane == job_lane and lane not in provided
            if step_level_unprovided or job_level_unprovided:
                problems.append(
                    f"  {name} job `{job_id}`: runs lane `{lane}`, which claims "
                    f"{', '.join(sorted(claims))}, with no `provision-gate-lane` step (lane: "
                    f"{lane}) before it (issue 2382: its preflight then refuses and no gate runs)")
    return problems


def self_test(lanes: dict) -> None:
    def wf(*steps, job_env=None):
        job = {"steps": list(steps)}
        if job_env:
            job["env"] = job_env
        return {"jobs": {"j": job}}
    prov = {"run": "bash scripts/ci/provision-gate-lane.sh build"}
    use = {"run": "just check build", "env": {"NROS_GATE_SCOPE": "build"}}
    assert check_workflow("t", wf(prov, use), lanes) == []
    comp = {"uses": PROVISION_ACTION, "with": {"lane": "build"}}
    assert check_workflow("t", wf(comp, use), lanes) == [], "the composite did not count"
    assert check_workflow("t", wf(use, comp), lanes), "the composite AFTER the lane passed"
    assert check_workflow("t", wf({"uses": PROVISION_ACTION, "with": {"lane": "fast"}}, use),
                          lanes), "the composite for another lane passed"
    assert check_workflow("t", wf(use), lanes), "an unprovisioned build lane passed"
    assert check_workflow("t", wf(use, prov), lanes), "provisioning AFTER the lane passed"
    wrong = {"run": "bash scripts/ci/provision-gate-lane.sh fast"}
    assert check_workflow("t", wf(wrong, use), lanes), "provisioning another lane passed"
    # A lane that claims nothing fetched needs no step.
    runner = {"run": "just build tier2", "env": {"NROS_GATE_SCOPE": "runner"}}
    assert check_workflow("t", wf(runner), lanes) == []
    # Job-level scope.
    assert check_workflow("t", wf({"run": "just check fast"}, job_env={"NROS_GATE_SCOPE": "fast"}),
                          lanes), "an unprovisioned job-level fast lane passed"
    assert check_workflow("t", wf({"run": "bash scripts/ci/provision-gate-lane.sh fast"},
                                  job_env={"NROS_GATE_SCOPE": "fast"}), lanes) == []
    # A lane that does not exist.
    assert check_workflow("t", wf({"run": "x", "env": {"NROS_GATE_SCOPE": "nope"}}), lanes)

    # GitHub #7074 -- a gate run BY NAME provides what it reads.
    rows = [{"path": "third-party/e", "tiers": ["build"], "reads": "g-sub (a probe)"},
            {"path": "third-party/f", "tiers": ["fast"], "reads": "g-other"}]
    needs = {"g-sub": {"submodules"}, "g-plain": set(), "g-orphan": {"submodules"}}
    run_sub = {"run": "just check g-sub"}
    by_name = lambda *steps: check_by_name("t", wf(*steps), lanes, rows, needs)  # noqa: E731
    assert by_name(run_sub), "a by-name gate reading an unfetched submodule passed"
    assert by_name({"run": "just check g-plain"}) == [], "a gate with no submodule need was refused"
    reader = {"run": 'if ! p="$(python3 scripts/lib/lane_provision.py submodules --read-by g-sub)"; '
                     'then exit 1; fi'}
    assert by_name(reader, run_sub) == [], "the table reader naming the gate did not count"
    assert by_name(run_sub, reader), "provisioning AFTER the gate passed"
    other = {"run": "python3 scripts/lib/lane_provision.py submodules --read-by g-other"}
    assert by_name(other, run_sub), "the reader for another gate passed"
    literal = {"run": "git submodule update --init --depth 1 \\\n  third-party/e"}
    assert by_name(literal, run_sub) == [], "a literal update of the row's path did not count"
    assert by_name({"run": "git submodule update --init third-party/f"}, run_sub), \
        "a literal update of another path passed"
    assert by_name({"uses": PROVISION_ACTION, "with": {"lane": "build"}}, run_sub) == [], \
        "a lane provisioner whose tiers cover the row did not count"
    assert by_name({"uses": PROVISION_ACTION, "with": {"lane": "fast"}}, run_sub), \
        "a lane provisioner whose tiers miss the row passed"
    assert by_name({"run": "just check g-orphan"}), "a gate needing submodules no row names passed"


def main() -> int:
    with open(REPO / ".config" / "gate-lanes.toml", "rb") as f:
        lanes = tomllib.load(f).get("lane", {})
    self_test(lanes)
    rows = lane_provision.submodule_rows(lane_provision.load())
    needs = recipe_needs()
    problems = []
    for p in sorted((REPO / ".github" / "workflows").glob("*.yml")):
        doc = yaml.safe_load(p.read_text()) or {}
        problems += check_workflow(f".github/workflows/{p.name}", doc, lanes)
        problems += check_by_name(f".github/workflows/{p.name}", doc, lanes, rows, needs)
    if problems:
        print("check-gate-lane-provisioned: a job runs a gate lane without providing its claims:",
              file=sys.stderr)
        print("\n".join(problems), file=sys.stderr)
        return 1
    print("check-gate-lane-provisioned OK -- every job running a lane with fetched claims "
          "provisions it first, and every gate run by name is given the submodules it reads")
    return 0


if __name__ == "__main__":
    sys.exit(main())
