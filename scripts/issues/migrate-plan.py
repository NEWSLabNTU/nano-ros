#!/usr/bin/env python3
"""Plan the move of open docs/issues files and active phases to GitHub issues.

Dry run only: it reads the checked-out tree and the `issues-mirror` branch
(git fetch, no API call), and writes nothing to GitHub. It prints the plan (one
record per issue to create or reuse) as JSON lines, or a summary with --summary.

    migrate-plan.py [--summary] [--self-test] [--no-fetch]

Run it in a checkout of the revision to plan from. Links in the plan point at
that checkout's HEAD commit.

Each open issue file becomes one issue (kind `issue`):
  - title: the frontmatter title;
  - labels: `area` -> A-, `type` -> C-, `severity` -> P-, and a held or
    parked marker near the top of the body -> S-held / S-parked;
  - body: a header naming the file and its old id, then the file body with
    repo-relative links rewritten to absolute links at HEAD.

Each active phase doc (any item not DONE or DROPPED) becomes one C-tracking
issue (kind `tracking`), or keeps the tracking issue its header names. Its
work items follow RFC-0149 D3 as amended 2026-12-05 (kind `work-item`,
the shape migrate-create.py reads; a parent always comes before its children):
  - an open item becomes a sub-issue titled `phase-NNN Wn — <title>`,
    labelled `C-work-item`, holding the item's text;
  - an item whose `- **Issue:**` line names an issue reuses that issue
    (`reuse`), open or closed, renamed to that title;
  - `status` and `owner` are its starting board fields: Done when finished,
    Held when blocked, held or parked, In progress when the doc names an
    `nros N` owner, else Todo;
  - a lettered item (W11a) is a sub-issue of its numbered item's issue (W11)
    when that item has one, else of the tracking issue;
  - a finished item with no issue stays a ticked line in its parent's body,
    under "Done before the migration".

Reported, never guessed: an area or type with no mapping; an issue named by
two items; an item whose doc status disagrees with its issue's state in the
mirror. HAND_ITEMS holds the decisions made by hand for the last two. The
plan is not complete while the report is non-empty.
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
    "ci": "A-ci", "gates": "A-ci", "git": "A-ci", "merge-queue": "A-ci",
    "multi-session": "A-ci", "scripts": "A-ci", "census": "A-ci", "disk": "A-infra", "runners": "A-ci",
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
    "qos": "A-runtime",
    "rmw-zenoh": "A-rmw-zenoh", "zenoh": "A-rmw-zenoh",
    "rmw-xrce": "A-rmw-xrce", "xrce": "A-rmw-xrce",
    "rmw-cyclonedds": "A-rmw-cyclonedds",
    "platform": "A-platform", "boards": "A-platform", "hardware": "A-platform",
    "baremetal": "A-platform", "smoltcp": "A-platform", "can": "A-platform",
    "px4": "A-platform", "integrations": "A-platform", "linux": "A-platform",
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
# an item status word -> the S- label its sub-issue carries
ITEM_LABEL = {"BLOCKED": "S-blocked", "HELD": "S-held", "PARKED": "S-parked"}
WORK_ITEM = "C-work-item"
# Item cases decided by hand (RFC-0149 D3 amendment), keyed (phase, item id).
#   "own_issue": the doc's Issue: line names another item's issue; this item
#                gets a new issue of its own.
#   "follow_issue": the doc status disagrees with the issue's state; the
#                issue's state wins, and the doc line goes when W11e strips it.
#   "follow_doc": the doc status disagrees with the issue's state; the doc
#                wins, and the record carries "reopen": true (an issue closed
#                by a merge that did not finish the item).
# An entry whose case no longer arises is reported, so the table stays true.
HAND_ITEMS = {
    (596, "W2"): ("own_issue", "#5199 is W1's issue (the quick tier); the rdeps() "
                  "selection is its own item"),
}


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
        # the item's text for its sub-issue: everything but the Status and
        # Issue lines, which the board and the sub-issue link replace
        body = re.sub(r"^- \*\*(Status|Issue):\*\*.*\n(?:  +\S.*\n)*", "", section, flags=re.M)
        own = re.search(r"^- \*\*Owners?:\*\* (nros \d+)", section, re.M)
        items.append({"id": m.group(1), "title": m.group(2).strip(), "status": status,
                      "issue": int(iss.group(1)) if iss else None, "text": body.strip("\n"),
                      "owner": own.group(1) if own else None})
    return items


def short_title(text: str, limit: int = 120) -> str:
    """A title from an item's text: the whole text if it fits, else cut at a word."""
    text = " ".join(text.split())
    if len(text) <= limit:
        return text
    return text[:limit].rsplit(" ", 1)[0].rstrip(",;:—-") + " …"


def checkbox_items(text: str) -> list[dict]:
    """A checklist of `- [x] I3: text` lines, as phase-478 and phase-566 keep. An
    item's text runs on over its indented continuation lines."""
    out = []
    for m in re.finditer(r"^- \[([ x])\] ([A-Z]\d+[a-z]?): *(.*(?:\n  +\S.*)*)", text, re.M):
        full = " ".join(m.group(3).split())
        out.append({"id": m.group(2), "title": short_title(full),
                    "status": "DONE" if m.group(1) == "x" else "OPEN", "issue": None,
                    "text": full if short_title(full) != full else ""})
    return out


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
READERS = {"466": lane_items}


def tracking_issue(text: str) -> int | None:
    """The tracking issue a phase doc's header already names, if any."""
    head = "\n".join(text.splitlines()[:12])
    m = re.search(r"Tracking(?: issue)?:\**\s*\[?#(\d+)", head)
    return int(m.group(1)) if m else None


def plan_phase(path: str, text: str, rev_sha: str) -> dict | None:
    title_m = re.search(r"^# (.+)$", text, re.M)
    num_hand = re.search(r"phase-(\d+)", path)
    hand = READERS.get(num_hand.group(1)) if num_hand else None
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
    return {"kind": "tracking", "phase": int(num), "source": path,
            "reuse": tracking_issue(text),
            "title": f"Tracking: phase-{num}, {title_m.group(1) if title_m else path}",
            "labels": ["C-tracking"], "items": items, "done_before": [],
            "body": f"Tracking issue for [phase-{num}]({REPO_URL}/blob/{rev_sha}/{path}). "
                    "The phase doc keeps the design detail; each open work item is a "
                    "sub-issue of this one.\n"}


def done_section(lines: list[str]) -> str:
    return ("\n## Done before the migration\n\n" + "\n".join(lines) + "\n") if lines else ""


def plan_items(track: dict, rev_sha: str, state: dict[int, str] | None,
               shared: set[int], reports: list[str], used: set) -> list[dict]:
    """The sub-issue records of one tracking record, per RFC-0149 D3 (2026-12-05).
    `state` maps issue number -> OPEN/CLOSED from the mirror (None: unavailable);
    `shared` holds the issue numbers more than one item names."""
    num, path = track["phase"], track["source"]
    recs: dict[str, dict] = {}
    out: list[dict] = []
    for it in track["items"]:
        key = (num, it["id"])
        decision = HAND_ITEMS.get(key, (None, ""))[0]
        issue = it["issue"]
        done = it["status"] in ITEM_DONE
        if issue is not None and decision == "own_issue":
            used.add(key)
            issue = None
        elif issue in shared:
            reports.append(f"{path}: {it['id']} names #{issue}, which another item names too; "
                           "decide by hand (HAND_ITEMS)")
        reopen = False
        if issue is not None and state is not None:
            st = state.get(issue)
            if st is None:
                reports.append(f"{path}: {it['id']} names #{issue}, which the mirror does not hold")
            elif done != (st == "CLOSED"):
                if decision == "follow_issue":
                    used.add(key)
                    done = st == "CLOSED"
                elif decision == "follow_doc":
                    used.add(key)
                    reopen = not done
                else:
                    reports.append(f"{path}: {it['id']} is {it['status']} in the doc but #{issue} "
                                   f"is {st}; decide by hand (HAND_ITEMS)")
        base = re.match(r"([A-Z]\d+)[a-z]$", it["id"])
        parent = recs.get(base.group(1)) if base else None
        if issue is None and done:
            line = f"- [x] {it['id']}: {it['title']}"
            (parent or track)["done_before"].append(line)
            continue
        labels = [WORK_ITEM] + ([ITEM_LABEL[it["status"]]]
                                if not done and it["status"] in ITEM_LABEL else [])
        intro = f"Work item {it['id']} of [phase-{num}]({REPO_URL}/blob/{rev_sha}/{path}).\n"
        text = absolute_links(it.get("text", ""), path, rev_sha)
        owner = it.get("owner")
        status = ("Done" if done else "Held" if len(labels) > 1
                  else "In progress" if owner else "Todo")
        rec = {"kind": "work-item", "phase": num, "item": it["id"], "source": path,
               "reuse": issue, "status": status, "owner": None if done else owner,
               "parent": {"phase": num, "item": parent["item"]} if parent else {"phase": num},
               "title": f"phase-{num} {it['id']} — {it['title']}",
               "labels": labels, "done_before": [],
               "body": intro + ("\n" + text + "\n" if text else "")}
        if reopen:
            rec["reopen"] = True
        recs[it["id"]] = rec
        out.append(rec)
    for r in [track, *out]:
        r["body"] += done_section(r["done_before"])
    return out


def item_issue_counts(tracks: list[dict]) -> set[int]:
    """Issue numbers named by more than one item, after the own_issue decisions."""
    from collections import Counter
    c = Counter(i["issue"] for t in tracks for i in t["items"]
                if i["issue"] is not None
                and HAND_ITEMS.get((t["phase"], i["id"]), ("",))[0] != "own_issue")
    return {n for n, k in c.items() if k > 1}


def mirror_state(fetch: bool) -> tuple[dict[int, str] | None, str]:
    sys.path.insert(0, str(ROOT / "scripts/lib"))
    import issues_mirror
    m = issues_mirror.load(fetch=fetch)
    if not m.ok:
        return None, m.why
    return {n: r.get("state", "") for n, r in m.issues.items()}, m.generated_at or ""


def build(fetch: bool = True) -> tuple[list[dict], list[str]]:
    sha = head_sha()
    files = sorted((ROOT / "docs/issues").glob("[0-9][0-9][0-9][0-9]-*.md"))
    files += sorted((ROOT / "docs/roadmap").glob("phase-[0-9]*-*.md"))
    issues: list[dict] = []
    tracks: list[dict] = []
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
            (issues if rec["kind"] == "issue" else tracks).append(rec)
    state, why = mirror_state(fetch)
    if state is None:
        unmapped.append(f"the issues mirror is unavailable ({why}): item issue states unchecked")
    shared = item_issue_counts(tracks)
    used: set = set()
    plan: list[dict] = list(issues)
    for t in tracks:
        subs = plan_items(t, sha, state, shared, unmapped, used)
        plan += [t, *subs]
    for key in sorted(set(HAND_ITEMS) - used):
        unmapped.append(f"HAND_ITEMS phase-{key[0]} {key[1]}: the case no longer arises; "
                        "drop the entry")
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
          "### W2 — b\n\n- **Status:** OPEN\n- **Issue:** [#77](u)\n- **Owner:** nros 7, with x.\n"
          "- Do [it](../x.md).\n\n"
          "### W2a — c\n\n- **Status:** BLOCKED (on W1)\n\n"
          "### W2b — d\n\n- **Status:** DONE\n\n"
          "### W3 — e\n\n- **Status:** DONE\n- **Issue:** [#78](u)\n\n## Notes\n")
    t = plan_phase("docs/roadmap/phase-9-thing.md", ph, sha)
    assert t is not None and t["reuse"] is None
    rep: list[str] = []
    subs = plan_items(t, sha, {77: "OPEN", 78: "CLOSED"}, set(), rep, set())
    assert rep == [], rep
    by = {r["item"]: r for r in subs}
    # a finished item with no issue: a ticked line in its parent's body
    assert sorted(by) == ["W2", "W2a", "W3"], by
    assert "## Done before the migration\n\n- [x] W1: a\n" in t["body"], t["body"]
    # a reused issue, open, with its text and absolute links; no Status/Issue lines
    w2 = by["W2"]
    assert (w2["reuse"], w2["status"], w2["owner"], w2["parent"]) == \
        (77, "In progress", "nros 7", {"phase": 9}), w2
    assert w2["kind"] == "work-item" and "reopen" not in w2, w2
    assert w2["title"] == "phase-9 W2 — b" and w2["labels"] == [WORK_ITEM], w2
    assert f"({REPO_URL}/blob/{sha}/docs/x.md)" in w2["body"] and "Status:" not in w2["body"]
    # a nested item: under its numbered item, with its status label; a finished
    # lettered item with no issue is a line in that item's body
    assert by["W2a"]["parent"] == {"phase": 9, "item": "W2"} and by["W2a"]["reuse"] is None
    assert (by["W2a"]["status"], by["W2a"]["owner"]) == ("Held", None), by["W2a"]
    assert by["W2a"]["labels"] == [WORK_ITEM, "S-blocked"], by["W2a"]
    assert "- [x] W2b: d" in w2["body"] and "W2b" not in t["body"]
    # a finished item with an issue: reused, attached closed
    assert (by["W3"]["reuse"], by["W3"]["status"], by["W3"]["owner"]) == (78, "Done", None)
    assert [r["item"] for r in subs].index("W2") < [r["item"] for r in subs].index("W2a")
    # reported cases: an issue two items name; a doc status the issue disagrees with
    t = plan_phase("docs/roadmap/phase-9-thing.md", ph.replace("#78", "#77"), sha)
    assert t is not None
    rep = []
    plan_items(t, sha, {77: "OPEN"}, item_issue_counts([t]), rep, set())
    assert len(rep) == 3 and all("#77" in r for r in rep), rep
    assert sum("another item names" in r for r in rep) == 2 and "DONE in the doc" in rep[2], rep
    rep = []
    plan_items(plan_phase("docs/roadmap/phase-9-thing.md", ph, sha), sha,
               {77: "CLOSED", 78: "CLOSED"}, set(), rep, set())
    assert rep == ["docs/roadmap/phase-9-thing.md: W2 is OPEN in the doc but #77 is CLOSED; "
                   "decide by hand (HAND_ITEMS)"], rep
    # the same two cases decided by hand
    saved = dict(HAND_ITEMS)
    try:
        HAND_ITEMS.update({(9, "W2"): ("follow_issue", "t"), (9, "W3"): ("own_issue", "t")})
        t = plan_phase("docs/roadmap/phase-9-thing.md", ph.replace("#78", "#77"), sha)
        assert t is not None
        rep, used = [], set()
        subs = plan_items(t, sha, {77: "CLOSED"}, item_issue_counts([t]), rep, used)
        by = {r["item"]: r for r in subs}
        assert rep == [] and used == {(9, "W2"), (9, "W3")}, (rep, used)
        assert by["W2"]["status"] == "Done" and "W3" not in by, by
        assert "- [x] W3: e" in t["body"], t["body"]
        # the doc wins: the item stays open, and its closed issue is reopened
        HAND_ITEMS[(9, "W2")] = ("follow_doc", "t")
        t = plan_phase("docs/roadmap/phase-9-thing.md", ph, sha)
        rep, used = [], set()
        by = {r["item"]: r for r in plan_items(t, sha, {77: "CLOSED", 78: "CLOSED"},
                                               set(), rep, used)}
        assert rep == [] and by["W2"]["reopen"] is True and by["W2"]["status"] == "In progress"
    finally:
        HAND_ITEMS.clear()
        HAND_ITEMS.update(saved)
    # a header that already names the tracking issue keeps it
    assert plan_phase("docs/roadmap/phase-9-thing.md", ph.replace(
        "# Phase 9: thing\n", "# Phase 9: thing\n\nTracking issue: [#5211](u)\n"), sha)["reuse"] == 5211
    assert plan_phase("docs/roadmap/phase-9-thing.md", ph.replace("OPEN", "DONE")
                      .replace("BLOCKED", "DONE"), sha) is None
    t = plan_phase("docs/roadmap/phase-9-thing.md", "# P\n\n## Why\n", sha)
    assert t is not None and t["kind"] == "no-items"
    t = plan_phase("docs/roadmap/phase-9-thing.md", "# P\n\n### W3a: c\n\nprose\n", sha)
    assert t is not None
    assert t["items"] == [{"id": "W3a", "title": "c", "status": "UNMARKED", "issue": None,
                           "text": "prose", "owner": None}], t
    t = plan_phase("docs/roadmap/phase-9-thing.md",
                   "# P\n\n### I1 -- a\n\n- [x] I1: a\n- [ ] T4: b\n", sha)
    assert t is not None and [(i["id"], i["status"]) for i in t["items"]] == \
        [("I1", "DONE"), ("T4", "OPEN")], t
    t = plan_phase("docs/roadmap/phase-9-thing.md",
                   "# P\n\n- [ ] I2: one\n  two\n- [ ] I3: " + "word " * 40 + "\n", sha)
    assert t is not None and t["items"][0]["title"] == "one two", t["items"][0]
    assert len(t["items"][1]["title"]) <= 122 and t["items"][1]["title"].endswith(" …")
    assert t["items"][1]["text"].count("word") == 40, t["items"][1]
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


def summary(plan: list[dict]) -> None:
    from collections import Counter
    issues = [r for r in plan if r["kind"] == "issue"]
    tracks = [r for r in plan if r["kind"] == "tracking"]
    subs = [r for r in plan if r["kind"] == "work-item"]
    new = [r for r in subs if r["reuse"] is None]
    reused = [r for r in subs if r["reuse"] is not None]
    kept = [t for t in tracks if t["reuse"]]
    print(f"{len(issues)} issues, {len(tracks)} tracking issues ({len(kept)} kept), "
          f"{len(subs)} work items ({len(new)} new, {len(reused)} reused: "
          f"{sum(r['status'] == 'Done' for r in reused)} of them done, "
          f"{sum(bool(r.get('reopen')) for r in reused)} to reopen); "
          "dry run, nothing written")
    print(f"to create: {len(issues) + len(tracks) - len(kept) + len(new)} issues; "
          f"to rename and attach: {len(reused)}")
    c = Counter(l for r in plan for l in r["labels"])
    print("labels:")
    for l, n in sorted(c.items()):
        print(f"  {l:20} {n}")
    held = [r["old_id"] for r in issues if {"S-held", "S-parked"} & set(r["labels"])]
    print(f"held or parked issues: {held}")
    held = [f"phase-{r['phase']} {r['item']}" for r in subs
            if {"S-held", "S-parked", "S-blocked"} & set(r["labels"])]
    print(f"held, parked or blocked work items: {len(held)}: {', '.join(held)}")
    print("decided by hand:")
    for (ph, item), (how, why) in sorted(HAND_ITEMS.items()):
        print(f"  phase-{ph} {item}: {how}: {why}")
    st = Counter(r["status"] for r in subs)
    print("board Status: " + ", ".join(f"{k} {v}" for k, v in sorted(st.items())))
    print(f"work items with an Owner: {sum(bool(r['owner']) for r in subs)}")
    print("per phase (tracking issue; work items open/all; done lines):")
    for t in tracks:
        mine = [r for r in subs if r["phase"] == t["phase"]]
        done = len(t["done_before"]) + sum(len(r["done_before"]) for r in mine)
        print(f"  phase-{t['phase']}: {'#' + str(t['reuse']) if t['reuse'] else 'new'}; "
              f"{sum(r['status'] != 'Done' for r in mine)}/{len(mine)}; {done}")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--summary", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--no-fetch", action="store_true",
                    help="read the last fetched issues mirror, no git fetch")
    a = ap.parse_args()
    self_test()
    if a.self_test:
        return 0
    plan, unmapped = build(fetch=not a.no_fetch)
    if a.summary:
        summary(plan)
    else:
        for r in plan:
            print(json.dumps(r, ensure_ascii=False))
    for u in unmapped:
        print(f"unmapped: {u}", file=sys.stderr)
    return 1 if unmapped else 0


if __name__ == "__main__":
    sys.exit(main())
