#!/usr/bin/env python3
"""Plan the move of open docs/issues files and active phases to GitHub issues.

Dry run only: it reads the checked-out tree, never the GitHub API, and writes
nothing to GitHub. It prints the plan (one record per issue to create) as
JSON lines, or a summary table with --summary.

    migrate-plan.py [--summary] [--self-test]

Run it in a checkout of the revision to plan from. Links in the plan point at
that checkout's HEAD commit.

Each open issue file becomes one issue:
  - title: the frontmatter title;
  - labels: `area` -> A-, `type` -> C-, `severity` -> P-, and a held or
    parked marker near the top of the body -> S-held / S-parked;
  - body: a header naming the file and its old id, then the file body with
    repo-relative links rewritten to absolute links at HEAD.

Each active phase doc (any item not DONE or DROPPED) becomes one C-tracking
issue whose body is the work-item checklist: one box per `### Wn` heading,
ticked when its Status is DONE or DROPPED.

An area or type with no mapping is reported, never guessed; the plan is not
complete while the report is non-empty.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

REPO_URL = "https://github.com/NEWSLabNTU/nano-ros"

# frontmatter `area` value -> A- label. Keep in step with the repo's labels.
AREA = {
    "build": "A-build", "cmake": "A-build", "toolchain": "A-build", "setup": "A-build",
    "sdk": "A-build", "submodules": "A-build", "templates": "A-build", "store": "A-build",
    "ci": "A-ci", "gates": "A-ci", "census": "A-ci", "disk": "A-infra", "runners": "A-ci",
    "testing": "A-testing", "test": "A-testing", "fixtures": "A-testing", "qemu": "A-testing",
    "release": "A-release",
    "cli": "A-cli", "tooling": "A-cli", "orchestration": "A-cli", "configure": "A-cli",
    "run": "A-cli", "launch": "A-cli",
    "executor": "A-runtime", "runtime": "A-runtime", "memory": "A-runtime",
    "params": "A-runtime", "lifecycle": "A-runtime", "scheduling": "A-runtime",
    "c-api": "A-runtime", "cpp": "A-runtime", "rust-api": "A-runtime", "api": "A-runtime",
    "rust": "A-runtime",
    "nros-node": "A-runtime", "components": "A-runtime", "logging": "A-runtime",
    "timing": "A-runtime", "time": "A-runtime", "clock": "A-runtime",
    "real-time": "A-runtime", "serdes": "A-runtime", "sizing": "A-runtime",
    "stack-floor": "A-runtime", "stack": "A-runtime", "entry": "A-runtime",
    "contract": "A-runtime", "safety": "A-runtime", "smp": "A-runtime", "rtic": "A-runtime",
    "codegen": "A-runtime", "rmw": "A-runtime", "rmw-wire": "A-runtime",
    "interop": "A-runtime", "transport": "A-runtime", "bridge": "A-runtime",
    "rmw-zenoh": "A-rmw-zenoh", "zenoh": "A-rmw-zenoh",
    "rmw-xrce": "A-rmw-xrce", "xrce": "A-rmw-xrce",
    "rmw-cyclonedds": "A-rmw-cyclonedds",
    "platform": "A-platform", "boards": "A-platform", "hardware": "A-platform",
    "baremetal": "A-platform", "smoltcp": "A-platform", "can": "A-platform",
    "px4": "A-platform", "integrations": "A-platform",
    "zephyr": "A-zephyr", "freertos": "A-freertos", "nuttx": "A-nuttx", "threadx": "A-threadx",
    "book": "A-docs", "docs": "A-docs", "education": "A-docs", "examples": "A-docs",
}
TYPE = {
    "bug": ["C-bug"], "tech-debt": ["C-tech-debt"], "chore": ["C-tech-debt"],
    "perf": ["C-tech-debt"], "enhancement": ["C-feature"], "feature": ["C-feature"],
    "limitation": ["C-limitation"], "test-gap": ["C-test-gap"],
    "design-question": ["C-feature", "S-needs-ruling"],
}
SEVERITY = {"high": "P-high", "medium": "P-medium", "low": "P-low"}
# A held or parked marker: a bold line near the top of the body.
HOLD = [(re.compile(r"^\*\*(Held|On hold)\b", re.M), "S-held"),
        (re.compile(r"^\*\*Parked\b", re.M), "S-parked")]
HOLD_WINDOW = 40  # lines of body searched for a marker
ITEM_DONE = {"DONE", "DROPPED"}


ROOT = Path(__file__).resolve().parents[2]


def head_sha() -> str:
    return subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], check=True,
                          capture_output=True, text=True).stdout.strip()


def frontmatter(text: str) -> tuple[dict[str, str], str]:
    m = re.match(r"---\n(.*?)\n---\n?", text, re.S)
    if not m:
        return {}, text
    fm = {}
    for line in m.group(1).splitlines():
        kv = re.match(r"([\w-]+):\s*(.*)", line)
        if kv:
            fm[kv.group(1)] = kv.group(2).strip().strip('"')
    return fm, text[m.end():]


def split_list(v: str) -> list[str]:
    return [x.strip().strip('"') for x in re.split(r"[,\[\]]", v) if x.strip().strip('"')]


def absolute_links(body: str, path: str, rev_sha: str) -> str:
    """Rewrite relative markdown links to blob links at the revision."""
    base = path.rsplit("/", 1)[0]

    def fix(m: re.Match) -> str:
        target = m.group(2)
        if re.match(r"[a-z]+:|#|/", target):
            return m.group(0)
        parts = base.split("/")
        for seg in target.split("/"):
            if seg == "..":
                parts.pop()
            elif seg != ".":
                parts.append(seg)
        return f"{m.group(1)}({REPO_URL}/blob/{rev_sha}/{'/'.join(parts)})"

    return re.sub(r"(\[[^\]]*\])\(([^)\s]+)\)", fix, body)


def plan_issue(path: str, text: str, rev_sha: str, unmapped: list[str]) -> dict | None:
    fm, body = frontmatter(text)
    if fm.get("status") != "open":
        return None
    labels: list[str] = []
    for a in split_list(fm.get("area", "")):
        if a in AREA:
            labels.append(AREA[a])
        else:
            unmapped.append(f"{path}: area {a!r}")
    t = fm.get("type", "")
    if t in TYPE:
        labels += TYPE[t]
    else:
        unmapped.append(f"{path}: type {t!r}")
    s = fm.get("severity", "")
    if s in SEVERITY:
        labels.append(SEVERITY[s])
    elif s:
        unmapped.append(f"{path}: severity {s!r}")
    head = "\n".join(body.splitlines()[:HOLD_WINDOW])
    for rx, label in HOLD:
        if rx.search(head):
            labels.append(label)
    labels = sorted(set(labels))
    old = int(fm["id"])
    header = (f"Migrated from [`{path}`]({REPO_URL}/blob/{rev_sha}/{path}) "
              f"(issue {old:04d}).\n\n")
    if fm.get("related"):
        header += f"Related: {', '.join(split_list(fm['related']))}\n\n"
    return {"kind": "issue", "old_id": old, "source": path, "title": fm["title"],
            "labels": labels, "body": header + absolute_links(body.lstrip("\n"), path, rev_sha)}


def heading_items(text: str, prefix: str) -> list[dict]:
    """`### <prefix><n>` items with the status grammar of check-phase-item-status.py."""
    items = []
    for m in re.finditer(rf"^### ({prefix}\d+[a-z]?)\b[\s:.—–-]*(.*)$", text, re.M):
        rest = text[m.end():]
        nxt = re.search(r"^#{2,3} ", rest, re.M)
        section = rest[: nxt.start()] if nxt else rest
        st = re.search(r"^- \*\*Status:\*\* ([A-Z]+)\b", section, re.M)
        status = st.group(1) if st else "UNMARKED"
        iss = re.search(r"\*\*Issue:\*\*\s+\[#(\d+)\]", section)
        items.append({"id": m.group(1), "title": m.group(2).strip(), "status": status,
                      "issue": int(iss.group(1)) if iss else None})
    return items


def checkbox_items(text: str) -> list[dict]:
    """A checklist of `- [x] I3: text` lines, as phase-478 and phase-566 keep."""
    return [{"id": m.group(2), "title": m.group(3).strip(),
             "status": "DONE" if m.group(1) == "x" else "OPEN", "issue": None}
            for m in re.finditer(r"^- \[([ x])\] ([A-Z]\d+[a-z]?): *(.*)$", text, re.M)]


def lane_items(text: str) -> list[dict]:
    """Phase-466, a lane triage with no work items: one item per lane of its
    measurement table, done when the latest status table calls it green."""
    meas = re.search(r"^## The measurement\n(.*?)^## ", text, re.M | re.S)
    if not meas:
        return []
    lanes = re.findall(r"^\| `([^`]+)`[^|]*\|", meas.group(1), re.M)
    head = text[: meas.start()]
    green = set()
    for row in re.findall(r"^\|(.*)\|\s*$", head, re.M):
        cells = [c.strip() for c in row.split("|")]
        if cells and cells[-1] == "green":
            green.update(re.findall(r"`([^`]+)`", cells[0]))
    return [{"id": f"L{n}", "title": f"`{lane}` reports a verdict", "issue": None,
             "status": "DONE" if lane in green else "OPEN"}
            for n, lane in enumerate(lanes, 1)]


# Docs whose items are read another way, decided by hand (phase-596 W11b).
HAND = {"466": lane_items}


def plan_phase(path: str, text: str, rev_sha: str) -> dict | None:
    title_m = re.search(r"^# (.+)$", text, re.M)
    num_hand = re.search(r"phase-(\d+)", path)
    hand = HAND.get(num_hand.group(1)) if num_hand else None
    # `### Wn` items first; else the doc's own checklist; else items under
    # another letter (phase-512's `### Hn`).
    items = (hand(text) if hand else
             heading_items(text, "W") or checkbox_items(text)
             or heading_items(text, "[A-VX-Z]"))
    if not items:
        return {"kind": "no-items", "source": path}
    if all(i["status"] in ITEM_DONE for i in items):
        return None
    num_m = re.search(r"phase-(\d+)", path)
    assert num_m, path
    num = num_m.group(1)
    lines = [f"Tracking issue for [phase-{num}]({REPO_URL}/blob/{rev_sha}/{path}). "
             "The phase doc keeps the design detail; this issue keeps the checklist "
             "and the linked PRs.", ""]
    for i in items:
        box = "x" if i["status"] in ITEM_DONE else " "
        ref = f" (#{i['issue']})" if i["issue"] else ""
        lines.append(f"- [{box}] {i['id']}: {i['title']}{ref}")
    return {"kind": "tracking", "phase": int(num), "source": path,
            "title": f"Tracking: phase-{num}, {title_m.group(1) if title_m else path}",
            "labels": ["C-tracking"], "items": items, "body": "\n".join(lines) + "\n"}


def build() -> tuple[list[dict], list[str]]:
    sha = head_sha()
    files = sorted((ROOT / "docs/issues").glob("[0-9][0-9][0-9][0-9]-*.md"))
    files += sorted((ROOT / "docs/roadmap").glob("phase-[0-9]*-*.md"))
    plan: list[dict] = []
    unmapped: list[str] = []
    for f in files:
        p = f.relative_to(ROOT).as_posix()
        if p.startswith("docs/issues/"):
            rec = plan_issue(p, f.read_text(), sha, unmapped)
        else:
            rec = plan_phase(p, f.read_text(), sha)
        if rec and rec["kind"] == "no-items":
            unmapped.append(f"{p}: no `### Wn` work items, map by hand")
        elif rec:
            if rec["kind"] == "tracking" and any(i["status"] == "UNMARKED" for i in rec["items"]):
                unmapped.append(f"{p}: items with no status line, read as open: "
                                + ", ".join(i["id"] for i in rec["items"]
                                            if i["status"] == "UNMARKED"))
            plan.append(rec)
    return plan, unmapped


def self_test() -> None:
    sha = "0" * 40
    un: list[str] = []
    text = ("---\nid: 12\ntitle: \"A thing\"\nstatus: open\ntype: design-question\n"
            "area: zephyr, nope\nseverity: high\nrelated: [phase-1]\n---\n\n"
            "**Parked, awaiting a ruling.**\n\nSee [x](../roadmap/phase-1-a.md) and "
            "[y](https://e.x/) and [z](#here).\n")
    r = plan_issue("t/issues/0012-a.md", text, sha, un)
    assert r is not None
    assert r["labels"] == ["A-zephyr", "C-feature", "P-high", "S-needs-ruling", "S-parked"], r
    assert un == ["t/issues/0012-a.md: area 'nope'"], un
    assert f"{REPO_URL}/blob/{sha}/t/roadmap/phase-1-a.md" in r["body"]
    assert "(https://e.x/)" in r["body"] and "(#here)" in r["body"]
    assert plan_issue("t/issues/0013-b.md", text.replace("status: open", "status: resolved"),
                      sha, []) is None
    # a parked marker deep in the body is prose, not a status
    deep = text.replace("**Parked, awaiting a ruling.**", "\n" * 60 + "**Parked later.**")
    r = plan_issue("t/issues/0012-a.md", deep, sha, [])
    assert r is not None and "S-parked" not in r["labels"]
    ph = ("# Phase 9: thing\n\n### W1 — a\n\n- **Status:** DONE\n\n"
          "### W2 — b\n\n- **Status:** OPEN\n- **Issue:** [#77](u)\n\n## Notes\n")
    t = plan_phase("docs/roadmap/phase-9-thing.md", ph, sha)
    assert t is not None
    assert t["body"].count("- [x] W1: a") == 1 and "- [ ] W2: b (#77)" in t["body"], t["body"]
    assert plan_phase("docs/roadmap/phase-9-thing.md", ph.replace("OPEN", "DONE"), sha) is None
    t = plan_phase("docs/roadmap/phase-9-thing.md", "# P\n\n## Why\n", sha)
    assert t is not None and t["kind"] == "no-items"
    t = plan_phase("docs/roadmap/phase-9-thing.md", "# P\n\n### W3a: c\n\nprose\n", sha)
    assert t is not None
    assert t["items"] == [{"id": "W3a", "title": "c", "status": "UNMARKED", "issue": None}], t
    t = plan_phase("docs/roadmap/phase-9-thing.md",
                   "# P\n\n### I1 -- a\n\n- [x] I1: a\n- [ ] T4: b\n", sha)
    assert t is not None and [(i["id"], i["status"]) for i in t["items"]] == \
        [("I1", "DONE"), ("T4", "OPEN")], t
    t = plan_phase("docs/roadmap/phase-9-thing.md",
                   "# P\n\n### H1 — a\n\n- **Status:** BLOCKED (x)\n", sha)
    assert t is not None and t["items"][0]["id"] == "H1", t
    assert plan_phase("docs/roadmap/phase-9-thing.md", "# P\n\n- [x] W1: a\n", sha) is None
    lanes = ("# P\n\n| lane | cause |\n| --- | --- |\n| `gate`, `x` | green |\n\n"
             "## The measurement\n\n| lane | runs |\n| --- | --- |\n| `gate` | 1 |\n"
             "| `nightly` | 2 |\n\n## Next\n")
    t = plan_phase("t/roadmap/phase-466-x.md", lanes, sha)
    assert t is not None and [(i["title"], i["status"]) for i in t["items"]] == \
        [("`gate` reports a verdict", "DONE"), ("`nightly` reports a verdict", "OPEN")], t
    print("self-test ok", file=sys.stderr)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--summary", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    self_test()
    if a.self_test:
        return 0
    plan, unmapped = build()
    issues = [r for r in plan if r["kind"] == "issue"]
    tracks = [r for r in plan if r["kind"] == "tracking"]
    if a.summary:
        from collections import Counter
        c = Counter(l for r in issues for l in r["labels"])
        print(f"{len(issues)} issues, {len(tracks)} tracking issues; dry run, nothing written")
        for l, n in sorted(c.items()):
            print(f"  {l:20} {n}")
        held = [r["old_id"] for r in issues if {"S-held", "S-parked"} & set(r["labels"])]
        print(f"held or parked: {held}")
        for t in tracks:
            open_n = sum(i["status"] not in ITEM_DONE for i in t["items"])
            print(f"  phase-{t['phase']}: {open_n}/{len(t['items'])} items open")
    else:
        for r in plan:
            print(json.dumps(r, ensure_ascii=False))
    for u in unmapped:
        print(f"unmapped: {u}", file=sys.stderr)
    return 1 if unmapped else 0


if __name__ == "__main__":
    sys.exit(main())
