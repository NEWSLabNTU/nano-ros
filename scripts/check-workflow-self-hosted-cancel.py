#!/usr/bin/env python3
"""A job that can run on a SELF-HOSTED runner never uses `always()` in its `if:`.

`always()` runs a job even when its workflow run is CANCELLED. On a hosted
runner that costs a few free minutes. On a self-hosted runner it holds a
machine that someone cancelled the run to get back. On 2026-12-02 run-matrix's
pairwise job started on newslab-118 after its run was cancelled, twice, and
held the runner through a disk sweep that a release was waiting on.

`!cancelled()` keeps what `always()` is used for here (a failed or skipped
dependency still runs the job) and stops on a cancel. A job is self-hosted-
capable when its `runs-on` names `self-hosted` anywhere, including inside an
expression that picks a self-hosted label set on some events.

Hosted-only jobs (aggregators, coverage reporters) may keep `always()`: they
must report on a cancelled run, and they hold nothing.
"""
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent


def offenders(doc: dict, name: str) -> list[str]:
    out = []
    for job, spec in ((doc or {}).get("jobs") or {}).items():
        if not isinstance(spec, dict):
            continue
        cond = str(spec.get("if", ""))
        if "always()" in cond and "self-hosted" in str(spec.get("runs-on", "")):
            out.append(f"{name}: job `{job}`")
    return out


def self_test() -> int:
    cases = [
        ({"jobs": {"a": {"runs-on": ["self-hosted", "linux"], "if": "${{ always() }}"}}}, 1),
        ({"jobs": {"a": {"runs-on": "${{ x && fromJSON('[\"self-hosted\"]') || 'ubuntu-22.04' }}",
                         "if": "${{ always() && y }}"}}}, 1),
        ({"jobs": {"a": {"runs-on": ["self-hosted"], "if": "${{ !cancelled() }}"}}}, 0),
        ({"jobs": {"a": {"runs-on": "ubuntu-latest", "if": "always()"}}}, 0),
    ]
    bad = [i for i, (d, want) in enumerate(cases) if len(offenders(d, "t")) != want]
    if bad:
        print(f"check-workflow-self-hosted-cancel self-test: FAILED on case(s) {bad}", file=sys.stderr)
        return 1
    return 0


def main() -> int:
    if self_test():
        return 1
    files = sorted((ROOT / ".github" / "workflows").glob("*.yml"))
    bad = []
    for f in files:
        bad += offenders(yaml.safe_load(f.read_text()), f.name)
    if bad:
        print("check-workflow-self-hosted-cancel: FAIL -- a job that can run on a self-hosted runner "
              "uses `always()`, so a cancelled run still starts it and holds the machine:", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        print("Use `!cancelled()`: a failed or skipped dependency still runs the job; a cancel stops it.",
              file=sys.stderr)
        return 1
    print(f"check-workflow-self-hosted-cancel: OK ({len(files)} workflow(s); no self-hosted-capable job "
          "uses `always()`)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
