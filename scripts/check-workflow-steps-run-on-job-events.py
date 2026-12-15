#!/usr/bin/env python3
"""A job that runs on an event runs at least one of its checking steps there.

GitHub #6775. `check / test-lane-contracts (every PR + merge group +
nightly/manual)` was enabled on `pull_request` (phase-489 W9), but the three
steps that carry its verdict still carried `if:` conditions naming only
`merge_group` and `workflow_dispatch`. On a pull request the job checked
out, provisioned, skipped every test and went GREEN. #6724 was red in exactly
that lane under `just ci gate` while hosted CI, the required `CI` aggregate
included, said success. A green check that ran nothing is issue 1226's
shape: the status cannot tell "verified" from "not looked at".

The rule, per workflow job and per event the job can run on:

- The events a job can run on are the workflow's `on:` triggers, narrowed by
  the job's own `if:`.
- A step is a CHECKING step when its `run:` calls a `just` recipe other than
  provisioning (`just setup`, `just setup-*`, `just workspace install-*`,
  `just --*`): it is what makes the job's green mean something.
- On every event the job can run on, at least one checking step must be able
  to run. If the job has no checking step, the rule does not apply to it.

`if:` expressions are read for the event alone. `github.event_name == 'x'`,
`!= 'x'` and `contains(fromJSON('[...]'), github.event_name)` are decided;
any other term (`always()`, `!cancelled()`, `needs.*.outputs.*`, inputs) is
unknown and may go either way. So a step is refused only when its condition
is false for that event whatever the unknown terms are: a step that MIGHT
run is never a finding.

A self-test runs on every invocation.
"""

import glob
import itertools
import os
import re
import sys

import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# A `just` call that is not provisioning: `just setup`, `just setup-*`,
# `just workspace install-*` and `just --*` set a job up and decide nothing.
CHECKING = re.compile(
    r"(?m)^\s*(?:[^#\n]*[;&|]\s*)?just\s+"
    r"(?!setup\b|setup-|workspace\s+install-|-)[A-Za-z]"
)


def triggers(doc):
    """The events of a workflow's `on:` (PyYAML reads the key as True)."""
    on = doc.get("on", doc.get(True))
    if isinstance(on, str):
        return [on]
    if isinstance(on, list):
        return list(on)
    if isinstance(on, dict):
        return list(on)
    return []


def _strip(expr):
    e = str(expr).strip()
    m = re.fullmatch(r"\$\{\{(.*)\}\}", e, re.S)
    return (m.group(1) if m else e).strip()


def _tokens(expr):
    """`(`, `)`, `&&`, `||`, `!` and atoms. An atom is everything else up to
    the next operator at depth 0; a call's own parentheses stay inside it."""
    out, i, n = [], 0, len(expr)
    while i < n:
        c = expr[i]
        if c.isspace():
            i += 1
        elif expr.startswith("&&", i) or expr.startswith("||", i):
            out.append(expr[i : i + 2])
            i += 2
        elif c == "!" and not expr.startswith("!=", i):
            out.append("!")
            i += 1
        elif c in "()":
            out.append(c)
            i += 1
        else:
            j, depth, quote = i, 0, None
            while j < n:
                d = expr[j]
                if quote:
                    if d == quote:
                        quote = None
                elif d in "'\"":
                    quote = d
                elif d == "(":
                    depth += 1
                elif d == ")":
                    if depth == 0:
                        break
                    depth -= 1
                elif depth == 0 and (
                    expr.startswith("&&", j) or expr.startswith("||", j)
                ):
                    break
                j += 1
            out.append(expr[i:j].strip())
            i = j
    return out


def _parse(tokens):
    """A tree of ("or"|"and", a, b), ("not", a) and ("atom", text)."""
    pos = 0

    def peek():
        return tokens[pos] if pos < len(tokens) else None

    def take():
        nonlocal pos
        pos += 1
        return tokens[pos - 1]

    def unary():
        t = take()
        if t == "!":
            return ("not", unary())
        if t == "(":
            e = disj()
            if take() != ")":
                raise ValueError("unbalanced")
            return e
        return ("atom", t)

    def conj():
        e = unary()
        while peek() == "&&":
            take()
            e = ("and", e, unary())
        return e

    def disj():
        e = conj()
        while peek() == "||":
            take()
            e = ("or", e, conj())
        return e

    tree = disj()
    if pos != len(tokens):
        raise ValueError("trailing tokens")
    return tree


def _atom_value(atom, event):
    """True/False when the atom is decided by the event alone, else None."""
    a = re.sub(r"\s+", "", atom)
    m = re.fullmatch(r"contains\(fromJSON\('(\[.*\])'\),github\.event_name\)", a)
    if m:
        return event in yaml.safe_load(m.group(1))
    m = re.fullmatch(r"github\.event_name(==|!=)'([^']*)'", a)
    if m:
        return (m.group(2) == event) == (m.group(1) == "==")
    m = re.fullmatch(r"'([^']*)'(==|!=)github\.event_name", a)
    if m:
        return (m.group(1) == event) == (m.group(2) == "==")
    return None


def may_run(cond, event):
    """Whether a job or step with `if: cond` can run on `event`."""
    if cond is None:
        return True
    if isinstance(cond, bool):
        return cond
    try:
        tree = _parse(_tokens(_strip(cond)))
    except (ValueError, IndexError):
        return True  # unread: never a finding
    unknown = []

    def collect(t):
        if t[0] == "atom":
            if _atom_value(t[1], event) is None and t[1] not in unknown:
                unknown.append(t[1])
        else:
            for s in t[1:]:
                collect(s)

    collect(tree)
    if len(unknown) > 12:
        return True

    def ev(t, env):
        k = t[0]
        if k == "atom":
            v = _atom_value(t[1], event)
            return env[t[1]] if v is None else v
        if k == "not":
            return not ev(t[1], env)
        a, b = ev(t[1], env), ev(t[2], env)
        return (a and b) if k == "and" else (a or b)

    for values in itertools.product([False, True], repeat=len(unknown)):
        if ev(tree, dict(zip(unknown, values))):
            return True
    return False


def checking_steps(job):
    return [
        s
        for s in job.get("steps") or []
        if isinstance(s, dict) and CHECKING.search(str(s.get("run") or ""))
    ]


def problems_in(doc, name):
    out = []
    events = triggers(doc)
    for job_id, job in (doc.get("jobs") or {}).items():
        if not isinstance(job, dict) or "uses" in job:
            continue
        steps = checking_steps(job)
        if not steps:
            continue
        for event in events:
            if not may_run(job.get("if"), event):
                continue
            if not any(may_run(s.get("if"), event) for s in steps):
                names = ", ".join(f"`{s.get('name') or s.get('run', '').strip()[:40]}`" for s in steps)
                out.append(
                    f"{name}: job `{job_id}` runs on `{event}` but every checking step "
                    f"skips there ({names}); it goes green having checked nothing. "
                    f"Let a step run on `{event}`, or take `{event}` off the job."
                )
    return out


def self_test():
    def doc(job_if, step_ifs, on=("pull_request", "merge_group")):
        steps = [{"name": "Checkout", "uses": "actions/checkout@v4"},
                 {"name": "setup", "run": "just setup-cli"}]
        for i, c in enumerate(step_ifs):
            s = {"name": f"check{i}", "run": f"source ./activate.sh\njust check thing{i}"}
            if c is not None:
                s["if"] = c
            steps.append(s)
        job = {"runs-on": "ubuntu-22.04", "steps": steps}
        if job_if is not None:
            job["if"] = job_if
        return {True: list(on), "jobs": {"j": job}}

    mg = "${{ contains(fromJSON('[\"merge_group\",\"workflow_dispatch\"]'), github.event_name) && !cancelled() }}"
    pr_mg = "${{ contains(fromJSON('[\"pull_request\",\"merge_group\"]'), github.event_name) && !cancelled() }}"
    job_all = "${{ always() && contains(fromJSON('[\"pull_request\",\"merge_group\"]'), github.event_name) && needs.changes.outputs.code != 'false' }}"
    cases = [
        # The #6775 shape: the job runs on PRs, its checks only in the queue.
        (doc(job_all, [mg, mg]), ["pull_request"]),
        (doc(job_all, [pr_mg, mg]), []),
        # A job that does not run on PRs is not asked to check on them.
        (doc("github.event_name == 'merge_group'", [mg]), []),
        # An unconditional checking step runs everywhere.
        (doc(None, [None]), []),
        # A step that MIGHT run (an unknown term) is never a finding.
        (doc(None, ["${{ github.event_name == 'merge_group' || inputs.force }}"]), []),
        # `!=` and a negation are read.
        (doc(None, ["${{ github.event_name != 'pull_request' }}"]), ["pull_request"]),
        (doc(None, ["${{ !(github.event_name == 'pull_request') }}"]), ["pull_request"]),
        # Set-up alone carries no verdict, so the rule does not apply.
        (doc(None, []), []),
    ]
    for d, want in cases:
        got = [p.split("runs on `")[1].split("`")[0] for p in problems_in(d, "t")]
        if got != want:
            print(f"self-test FAILED: want {want}, got {got} for {d['jobs']['j']}", file=sys.stderr)
            return False
    if (
        not CHECKING.search("set -e\njust check x")
        or CHECKING.search("just setup-cli")
        or CHECKING.search("just setup")
        or CHECKING.search("source ./activate.sh\njust workspace install-corrosion")
    ):
        print("self-test FAILED: the checking-step pattern", file=sys.stderr)
        return False
    return True


def main():
    if not self_test():
        return 1
    out = []
    files = sorted(glob.glob(os.path.join(ROOT, ".github/workflows/*.yml")))
    for path in files:
        with open(path, encoding="utf-8") as f:
            d = yaml.safe_load(f)
        if isinstance(d, dict):
            out += problems_in(d, os.path.relpath(path, ROOT))
    if out:
        print("check-workflow-steps-run-on-job-events: FAILED (GitHub #6775)", file=sys.stderr)
        for p in out:
            print(f"  {p}", file=sys.stderr)
        return 1
    print(
        f"check-workflow-steps-run-on-job-events: OK ({len(files)} workflows; every job "
        "runs a checking step on each event it runs on; self-test passed)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
