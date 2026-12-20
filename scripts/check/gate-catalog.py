#!/usr/bin/env python3
"""gate-catalog: the `just check` gates and their metadata, as the recipes state it.

GitHub #7182. Every gate recipe carries its own record as attributes:

    [metadata("tier", "<tier>"[, "<why>"])]   fast when absent
    [metadata("topic", "<topic>")]            required
    [metadata("family", "<family>")]          the scanner family, when it has one
    [metadata("issue", "#NNNN" | "docs-NNNN")]  the motivating defect
    [metadata("guideline", "GL-NNNN" | "none", "<why>")]
    [metadata("budget", "<N>s")]              optional
    [metadata("called-by", "<recipe>")]       optional

`just --dump` is the one reader. This prints it, so no document has to carry a
hand-written count of gates again:

    just check list                      every gate: name, tier, topic, family, issue
    just check list --topic docs         one topic
    just check list --tier live          one tier
    just check list --counts             totals by tier and by topic
    just check list --json               the records, for a tool

`--check` is the schema check: every gate has a topic from the vocabulary, a
known tier, and well-formed issue, guideline, budget and family fields.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

TIERS = ("fast", "build", "compile", "post-build", "live", "manual", "verb")
LANELESS = ("post-build", "live", "manual", "verb")
# The 17 topics of the gate audit (GitHub #7178), by readable name.
TOPICS = {
    "abi-mirrors": "ABI/FFI mirrors: bindgen, cbindgen, vtable, hand mirrors, weak symbols",
    "cargo-workspace": "cargo workspaces, lockfiles, submodule pins",
    "cmake-build": "CMake/C/C++ build integration, formatting",
    "docs": "docs, book, ledgers, changelog",
    "fixtures": "fixture manifest, harness, staleness, nextest config",
    "codegen": "code generation and generated-artifact freshness",
    "knobs": "knob, config, sizing and census delivery",
    "lane-verbs": "lane verbs",
    "compile-lanes": "compile and test lanes: clippy, C++, CLI tests, workspace, sanitizers",
    "gate-meta": "gate and lane meta: placement, provisioning, skip protocol, shards, ratchets",
    "spellings": "retired names, vocabulary, spelling, literals, user text",
    "platforms": "platform, board and RTOS ports",
    "rmw": "RMW backends: zenoh, zpico, XRCE, Cyclone, router",
    "shell-hygiene": "shell and script hygiene",
    "test-source": "Rust test-source integrity",
    "ci-tooling": "CI workflows, runner image, release and queue tooling",
    "zephyr": "Zephyr, west, Kconfig",
}
# The scanner families of the audit's structure (GitHub #7178, #7184).
FAMILIES = ("retired-spellings", "shell-lint", "rust-test-lint", "knob-readers", "gate-map",
            "skip-protocol", "abi-mirrors", "docs-refs", "fmt", "tool-tests",
            "zephyr-source", "workflow-lint", "platform-lint", "fixture-lint", "cmake-lint")
ISSUE_RX = re.compile(r"^(#\d+|docs-\d{4})$")
GUIDE_RX = re.compile(r"^GL-\d{4}(?:\s*,\s*GL-\d{4})*$")
BUDGET_RX = re.compile(r"^\d+(?:\.\d+)?s$")


def dump() -> dict:
    out = subprocess.run(["just", "--dump", "--dump-format", "json"], cwd=ROOT,
                         capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def records(d: dict | None = None) -> list[dict]:
    """One record per gate recipe of the `check` module (a recipe with
    parameters is no gate and is left out)."""
    d = d if d is not None else dump()
    out = []
    for name, r in sorted(d["modules"]["check"]["recipes"].items()):
        if r.get("parameters"):
            continue
        md: dict[str, list[str]] = {}
        for a in r.get("attributes", []):
            if isinstance(a, dict) and isinstance(a.get("metadata"), list) and a["metadata"]:
                md[a["metadata"][0]] = a["metadata"][1:]
        tier = md.get("tier", ["fast"])
        out.append({
            "name": name,
            "tier": tier[0],
            "why": " ".join(tier[1:]) or None,
            "topic": (md.get("topic") or [None])[0],
            "family": (md.get("family") or [None])[0],
            "issue": (md.get("issue") or [None])[0],
            "guideline": md.get("guideline"),
            "budget": (md.get("budget") or [None])[0],
            "called_by": (md.get("called-by") or [None])[0],
        })
    return out


def problems(recs: list[dict]) -> list[str]:
    bad = []
    for r in recs:
        n = r["name"]
        if r["tier"] not in TIERS:
            bad.append(f"`{n}`: tier `{r['tier']}` is not one of {', '.join(TIERS)}")
        if r["tier"] in LANELESS and not r["why"]:
            bad.append(f"`{n}`: tier `{r['tier']}` needs a reason")
        if r["topic"] is None:
            bad.append(f"`{n}`: no `[metadata(\"topic\", …)]`; one of {', '.join(TOPICS)}")
        elif r["topic"] not in TOPICS:
            bad.append(f"`{n}`: topic `{r['topic']}` is not one of {', '.join(TOPICS)}")
        if r["family"] is not None and r["family"] not in FAMILIES:
            bad.append(f"`{n}`: family `{r['family']}` is not one of {', '.join(FAMILIES)}")
        if r["issue"] is not None and not ISSUE_RX.match(r["issue"]):
            bad.append(f"`{n}`: issue `{r['issue']}` is neither `#NNNN` (GitHub) nor `docs-NNNN`")
        g = r["guideline"]
        if g is not None and not (GUIDE_RX.match(g[0]) or (g[0] == "none" and len(g) > 1 and g[1].strip())):
            bad.append(f"`{n}`: guideline {g} is neither `GL-NNNN[, …]` nor `none` with a reason")
        if r["budget"] is not None and not BUDGET_RX.match(r["budget"]):
            bad.append(f"`{n}`: budget `{r['budget']}` is not `<seconds>s`")
    return bad


def render(recs: list[dict]) -> str:
    w = max((len(r["name"]) for r in recs), default=4)
    rows = [f"{'gate':{w}}  {'tier':10}  {'topic':15}  {'family':17}  issue"]
    for r in recs:
        rows.append(f"{r['name']:{w}}  {r['tier']:10}  {r['topic'] or '-':15}  "
                    f"{r['family'] or '-':17}  {r['issue'] or '-'}")
    return "\n".join(rows)


def counts(recs: list[dict]) -> str:
    by_tier = Counter(r["tier"] for r in recs)
    by_topic = Counter(r["topic"] for r in recs)
    lines = [f"{len(recs)} gates"]
    lines.append("by tier:  " + ", ".join(f"{by_tier[t]} {t}" for t in TIERS if by_tier[t]))
    lines.append("by topic:")
    for t, n in sorted(by_topic.items(), key=lambda x: (-x[1], x[0] or "")):
        lines.append(f"  {n:4}  {t or '(none)':15}  {TOPICS.get(t, '')}")
    return "\n".join(lines)


def self_test() -> None:
    def rec(name, *attrs, params=()):
        return name, {"parameters": list(params),
                      "attributes": [{"metadata": list(a)} for a in attrs]}
    d = {"modules": {"check": {"recipes": dict([
        rec("a", ("topic", "docs"), ("issue", "#7182"), ("guideline", "GL-0007")),
        rec("b", ("tier", "live", "needs the network"), ("topic", "rmw"),
            ("guideline", "none", "a probe")),
        rec("p", ("topic", "nope"), params=[{"name": "x"}]),
    ])}}}
    recs = records(d)
    assert [r["name"] for r in recs] == ["a", "b"], "a parameterized recipe is no gate"
    assert problems(recs) == [], problems(recs)
    assert "1 fast, 1 live" in counts(recs), counts(recs)
    for attrs, what in [
        ((("topic", "docs"), ("tier", "gate")), "the retired tier `gate`"),
        ((("topic", "docs"), ("tier", "manual")), "a laneless tier with no reason"),
        ((), "a gate with no topic"),
        ((("topic", "abi"),), "a topic outside the vocabulary"),
        ((("topic", "docs"), ("issue", "1739")), "an issue in neither series"),
        ((("topic", "docs"), ("guideline", "none")), "`none` with no reason"),
        ((("topic", "docs"), ("family", "misc")), "a family outside the vocabulary"),
        ((("topic", "docs"), ("budget", "2 seconds")), "a malformed budget"),
    ]:
        bad = problems(records({"modules": {"check": {"recipes": dict([rec("x", *attrs)])}}}))
        assert bad, f"gate-catalog self-test: {what} was accepted"


def main(argv: list[str]) -> int:
    self_test()
    if argv == ["--self-test"]:
        print("gate-catalog: self-test OK")
        return 0
    recs = records()
    if "--check" in argv:
        bad = problems(recs)
        if bad:
            print("gate-catalog: gate metadata does not hold:", file=sys.stderr)
            for b in bad:
                print("  " + b, file=sys.stderr)
            return 1
        print(f"gate-catalog: OK ({len(recs)} gates, every one with a topic and a known tier)")
        return 0
    args = list(argv)
    for flag, key in (("--topic", "topic"), ("--tier", "tier"), ("--family", "family")):
        if flag in args:
            i = args.index(flag)
            if i + 1 >= len(args):
                print(f"gate-catalog: {flag} needs a value", file=sys.stderr)
                return 2
            want = args[i + 1]
            recs = [r for r in recs if r[key] == want]
            del args[i:i + 2]
    if "--json" in args:
        print(json.dumps(recs, indent=1))
    elif "--counts" in args:
        print(counts(recs))
    else:
        print(render(recs))
    rest = [a for a in args if a not in ("--json", "--counts")]
    if rest:
        print(f"gate-catalog: unknown argument(s): {' '.join(rest)}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
