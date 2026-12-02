#!/usr/bin/env python3
"""Gate (#5203): every self-hosted job asserts, FIRST, that its checkout and the checkout's parent are empty.

A self-hosted runner's `_work` is the runner container's own volume
(scripts/ci/runner-container.sh), so a job starts with nothing an earlier job
left there (issue 1476's class). The step in scripts/lib/fresh_workspace_step.py
checks that on the job itself, before `actions/checkout` writes anything, and
this gate keeps it there: a job whose `runs-on` can name `self-hosted` must
have exactly that step as its first. A step that drifted from the canonical
text, or moved after another, fails here, because a check that runs after the
checkout can no longer tell this job's files from an earlier job's.

The self-test runs on the normal path: a good job passes; a missing step, a
step that is not first and an edited step each fail.
"""
from __future__ import annotations

import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from fresh_workspace_step import NAME, STEP_YAML, step  # noqa: E402

try:
    import yaml
except ImportError:
    print("check-runner-fresh-workspace: FAILED — PyYAML is missing, so no workflow\n"
          "  was read. Install it: `just dev-tools --install`.", file=sys.stderr)
    sys.exit(1)

GATE = "check-runner-fresh-workspace"


def may_be_self_hosted(job) -> bool:
    return "self-hosted" in str(job.get("runs-on", ""))


def judge(doc, where, want):
    out = []
    for name, job in (doc.get("jobs") or {}).items():
        if not isinstance(job, dict) or not may_be_self_hosted(job):
            continue
        steps = job.get("steps") or []
        if not steps or steps[0] != want:
            at = next((k for k, s in enumerate(steps) if isinstance(s, dict)
                       and s.get("name") == NAME), None)
            why = ("has no such step" if at is None else
                   f"has it at position {at + 1}" if steps[at] == want else
                   "has a step of that name whose text differs")
            out.append(f"  {where} job {name!r}: may run self-hosted, so its FIRST step "
                       f"must be {NAME!r} as written in scripts/lib/fresh_workspace_step.py; "
                       f"it {why}.")
    return out


def self_test(want) -> list[str]:
    good = ("jobs:\n  j:\n    runs-on: [self-hosted, linux]\n    steps:\n"
            + STEP_YAML + "      - uses: actions/checkout@v4\n")
    bad = []
    cases = [
        ("good", good, False),
        ("missing", good.replace(STEP_YAML, ""), True),
        ("not first", good.replace(STEP_YAML, "") + STEP_YAML, True),
        ("edited", good.replace("exit 1", "exit 0"), True),
        ("hosted job needs none",
         "jobs:\n  j:\n    runs-on: ubuntu-22.04\n    steps:\n      - run: echo\n", False),
    ]
    for label, text, should_fail in cases:
        failed = bool(judge(yaml.safe_load(text), "selftest", want))
        if failed != should_fail:
            bad.append(f"  selftest case {label!r}: wanted {'a failure' if should_fail else 'a pass'}")
    return bad


def main() -> int:
    want = step()
    bad = self_test(want)
    if bad:
        print(f"{GATE}: SELF-TEST FAILED", *bad, sep="\n", file=sys.stderr)
        return 1
    out, n = [], 0
    for f in sorted((ROOT / ".github" / "workflows").glob("*.y*ml")):
        doc = yaml.safe_load(f.read_text(encoding="utf-8")) or {}
        n += sum(1 for j in (doc.get("jobs") or {}).values()
                 if isinstance(j, dict) and may_be_self_hosted(j))
        out += judge(doc, f.relative_to(ROOT), want)
    if n == 0:
        print(f"{GATE}: FAILED — no job may run self-hosted, so nothing was checked; "
              "a workflow parse that found no jobs reads like this too.", file=sys.stderr)
        return 1
    if out:
        print(f"{GATE}: FAILED", *out, sep="\n", file=sys.stderr)
        return 1
    print(f"{GATE}: OK — {n} job(s) that may run self-hosted each assert an empty "
          "workspace first (self-test: 5 cases).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
