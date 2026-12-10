#!/usr/bin/env python3
"""Label a newly opened issue `needs-triage` when nobody has triaged it yet
(phase-596 W12).

The issue forms (`.github/ISSUE_TEMPLATE/`) apply the label themselves. A
BLANK issue, which stays allowed, carries no labels, so this closes that
gap: an issue opened by someone who is not a maintainer, with no `A-` (area)
and no `C-` (class) label, gets `needs-triage`. A maintainer's issue is
left alone, because whoever files it has already decided what it is; so is
an issue that already has an area or a class label.

Usage (from `automation.yml`'s `needs-triage` job):
    issue-needs-triage.py --event "$GITHUB_EVENT_PATH" --repo OWNER/REPO
    issue-needs-triage.py --self-test

Triage itself (the first reply, area and priority labels, removing the label,
routing to an owner or a phase) is the manager's CI check, which lists the
queue with `just issues --untriaged`.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "lib"))
from issue_roles import ROLES, defaults_in  # noqa: E402

# GitHub's author_association values for people with write access here.
MAINTAINERS = {"OWNER", "MEMBER", "COLLABORATOR"}


def wants_label(issue: dict) -> tuple[bool, str]:
    """(label it?, why) for one issue payload."""
    labels = [lb["name"] if isinstance(lb, dict) else lb for lb in issue.get("labels") or []]
    if issue.get("pull_request"):
        return False, "a pull request, not an issue"
    if ROLES.triage in labels:
        return False, f"already labelled {ROLES.triage}"
    if (issue.get("user") or {}).get("type") == "Bot":
        return False, "opened by a bot"
    assoc = issue.get("author_association", "NONE")
    if assoc in MAINTAINERS:
        return False, f"opened by a maintainer ({assoc})"
    triaged = [lb for lb in labels if ROLES.is_area(lb) or ROLES.is_class(lb)]
    if triaged:
        return False, f"already has {', '.join(triaged)}"
    return True, (f"opened by {assoc.lower()} with no {ROLES.area_prefix}/"
                  f"{ROLES.class_prefix} label")


def self_test() -> int:
    with defaults_in(globals()):
        return _self_test()


def _self_test() -> int:
    def issue(assoc="NONE", labels=(), bot=False, pr=False):
        d = {"number": 1, "author_association": assoc,
             "labels": [{"name": n} for n in labels],
             "user": {"type": "Bot" if bot else "User"}}
        if pr:
            d["pull_request"] = {"url": "u"}
        return d
    cases = [
        ("a blank issue from an outsider is labelled", issue(), True),
        ("a first-time contributor too", issue("FIRST_TIME_CONTRIBUTOR"), True),
        ("a past contributor (no write access) too", issue("CONTRIBUTOR"), True),
        ("an outsider's issue with only a P- label is labelled", issue(labels=["P-low"]), True),
        ("a form issue already labelled is left alone", issue(labels=["needs-triage", "C-bug"]), False),
        ("a maintainer's blank issue is left alone", issue("MEMBER"), False),
        ("the owner's too", issue("OWNER"), False),
        ("a collaborator's too", issue("COLLABORATOR"), False),
        ("an issue with an area label is triaged", issue(labels=["A-ci"]), False),
        ("an issue with a class label is triaged", issue(labels=["C-feature"]), False),
        ("a bot's issue is left alone", issue(bot=True), False),
        ("a pull request is never labelled", issue(pr=True), False),
    ]
    bad = 0
    for name, d, want in cases:
        got, why = wants_label(d)
        ok = got == want
        bad += not ok
        print(f"  {'ok  ' if ok else 'FAIL'} {name} ({why})")
    if bad:
        print(f"issue-needs-triage self-test: FAILED ({bad})")
        return 1
    print(f"issue-needs-triage self-test: OK ({len(cases)} checks)")
    return 0


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--event", help="the issues event payload ($GITHUB_EVENT_PATH)")
    ap.add_argument("--repo", help="OWNER/REPO")
    ap.add_argument("--dry-run", action="store_true", help="decide, do not label")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args(argv)
    if a.self_test:
        return self_test()
    if self_test_quiet():
        print("issue-needs-triage: the decision fails its own self-test; not labelling",
              file=sys.stderr)
        return 2
    if not a.event or not a.repo:
        ap.error("--event and --repo are required")
    with open(a.event, encoding="utf-8") as f:
        issue = json.load(f).get("issue") or {}
    n = issue.get("number")
    label, why = wants_label(issue)
    print(f"issue-needs-triage: #{n}: {'label' if label else 'leave'} ({why})")
    if label and not a.dry_run:
        subprocess.run(["gh", "issue", "edit", str(n), "--repo", a.repo,
                        "--add-label", ROLES.triage], check=True)
    return 0


def self_test_quiet() -> int:
    """Run the self-test silently (check-gate-selftests: on the normal path)."""
    import contextlib
    import io
    with contextlib.redirect_stdout(io.StringIO()):
        return self_test()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
