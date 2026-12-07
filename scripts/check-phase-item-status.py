#!/usr/bin/env python3
"""Every work item in a phase doc states its status on one line.

User ruling, 2026-11-12: "Ensure the implementation work for each design is
always be tracked by phase docs to maintain the progress and acceptance
status". `check-rfc-phase-tracking` ties each RFC to its phases. This gate
makes a phase answer "what is done?" item by item, without reading prose.

A work item is a `### W<n>` heading (`### W3`, `### W3a`). Its section runs to
the next `###` or `##` heading. The section carries exactly one line:

    - **Status:** OPEN
    - **Status:** DONE (<when, and the PR or commit>)
    - **Status:** BLOCKED (<what it waits on>)
    - **Status:** DROPPED (<why>)

DONE, BLOCKED and DROPPED need a non-empty parenthesis; OPEN may carry one.

Rules:

1. A section with two status lines, or a status word outside the four, fails.
2. An item in an ARCHIVED phase (`docs/roadmap/archived/`) may not be OPEN or
   BLOCKED. Archiving is the claim that the phase is finished.
3. A missing status line is a RATCHET. `.config/phase-item-status-baseline.txt`
   counts the unmarked items per phase doc, keyed by file name so that
   archiving a doc keeps its count. A doc's count may not RISE above its
   baseline, and a doc not in the baseline (every new phase) must mark every
   item. A count that FALLS passes silently: a phase PR that marks items never
   has to touch the baseline file, so two PRs marking items in one doc never
   conflict on it (the issue 0883/0884 shape, a committed file every PR edits).
   The baseline is lowered in its own periodic `--update` PR; `--report` shows
   how far it has fallen behind.

4. A MAPPED doc, one whose phase moved to a GitHub tracking issue (phase-596
   W11e), carries `**Tracking:** #N` under its title, and from then on the
   tracking issue is the only live status (user ruling, 2026-12-02). So:
   - its work items carry NO `- **Status:**` line (rules 1-3 do not apply);
   - its Tracking line matches docs/issues/MIGRATED.jsonl's line for its
     phase, `{"phase": N, "number": M}` (a work item's line, which also
     names an `item`, is not a phase's);
   - every phase MIGRATED.jsonl maps has a doc carrying its Tracking line.
   With the issues mirror at hand (the last fetched copy; this gate never
   fetches), the tracking issue must carry `C-tracking`, and an ARCHIVED
   mapped doc's tracking issue must be closed. Without the mirror those two
   are reported NOT VERIFIED, never failed.

A self-test runs on every invocation.

    check-phase-item-status.py            # the gate
    check-phase-item-status.py --update   # lower the baseline (never raise it)
    check-phase-item-status.py --report   # unmarked items, per doc
"""

import glob
import os
import re
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(".config", "phase-item-status-baseline.txt")

ITEM_RE = re.compile(r"^### (W\d+[a-z]?)\b.*$", re.M)
# In a MAPPED doc every lettered item the migration read (phase-512's `H2`,
# not only `W`) must have lost its status line; migrate-docs strips them all.
MAPPED_ITEM_RE = re.compile(r"^### ([A-Z]\d+[a-z]?)\b.*$", re.M)
NEXT_RE = re.compile(r"^#{2,3} ", re.M)
STATUS_RE = re.compile(r"^- \*\*Status:\*\* ([A-Z]+)\b(.*)$", re.M)
ANY_STATUS_RE = re.compile(r"^- \*\*Status:\*\*", re.M)
TRACKING_RE = re.compile(r"^\*\*Tracking:\*\* #(\d+)\s*$", re.M)
PHASE_RE = re.compile(r"^phase-(\d+)")
MIGRATED = os.path.join("docs", "issues", "MIGRATED.jsonl")
WORDS = {"OPEN", "DONE", "BLOCKED", "DROPPED"}
NEEDS_REASON = {"DONE", "BLOCKED", "DROPPED"}


def items(text, rx=ITEM_RE):
    """[(item id, section text)] in document order."""
    out = []
    for m in rx.finditer(text):
        start = m.end()
        nxt = NEXT_RE.search(text, start)
        out.append((m.group(1), text[start: nxt.start() if nxt else len(text)]))
    return out


def judge_doc(text, archived):
    """(unmarked item ids, hard errors)."""
    unmarked, errors = [], []
    if TRACKING_RE.search(text):
        for wid, body in items(text, MAPPED_ITEM_RE):
            if ANY_STATUS_RE.search(body):
                errors.append(f"{wid}: a status line in a doc with a Tracking line; the "
                              f"tracking issue is the live status, so drop the line")
        return unmarked, errors
    for wid, body in items(text):
        lines = STATUS_RE.findall(body)
        if not lines:
            unmarked.append(wid)
            continue
        if len(lines) > 1:
            errors.append(f"{wid}: {len(lines)} status lines, want one")
            continue
        word, rest = lines[0]
        rest = rest.strip()
        if word not in WORDS:
            errors.append(f"{wid}: status `{word}` is not one of {', '.join(sorted(WORDS))}")
        elif word in NEEDS_REASON and not re.match(r"^\(\s*\S.*\)", rest):
            errors.append(f"{wid}: `{word}` needs a parenthesis saying when or why")
        elif archived and word in ("OPEN", "BLOCKED"):
            errors.append(f"{wid}: `{word}` in an archived phase (archiving claims it is finished)")
    return unmarked, errors


def phase_docs(root):
    out = []
    for archived, pat in ((False, "docs/roadmap/phase-*.md"), (True, "docs/roadmap/archived/phase-*.md")):
        for p in sorted(glob.glob(os.path.join(root, pat))):
            with open(p, encoding="utf8", errors="replace") as fh:
                out.append((os.path.basename(p), os.path.relpath(p, root), archived, fh.read()))
    return out


def read_baseline(root):
    out = {}
    path = os.path.join(root, BASELINE)
    if os.path.isfile(path):
        with open(path, encoding="utf8") as fh:
            for line in fh:
                line = line.split("#", 1)[0].strip()
                if line:
                    name, count = line.split()
                    out[name] = int(count)
    return out


def read_tracking(root):
    """{phase: tracking issue number} from MIGRATED.jsonl's phase lines."""
    out = {}
    path = os.path.join(root, MIGRATED)
    if os.path.isfile(path):
        import json
        with open(path, encoding="utf8") as fh:
            for line in fh:
                if line.strip():
                    d = json.loads(line)
                    if "phase" in d and "item" not in d and "old" not in d:
                        out[int(d["phase"])] = int(d["number"])
    return out


def load_mirror(root):
    """The last fetched issues mirror, or None (this gate never fetches)."""
    sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
    try:
        import issues_mirror
        m = issues_mirror.load(root, fetch=False)
    except Exception:  # noqa: BLE001 -- any failure to read is "not verified"
        return None
    return m if m.ok else None


def judge_tracking(root, docs, mirror):
    """(errors, notes) for rule 4 over [(name, rel, archived, text)]."""
    errors, notes = [], []
    want = read_tracking(root)
    seen = set()
    for name, rel, archived, text in docs:
        got = TRACKING_RE.findall(text)
        if not got:
            continue
        pm = PHASE_RE.match(name)
        phase = int(pm.group(1)) if pm else None
        if len(got) > 1:
            errors.append(f"{rel}: {len(got)} Tracking lines, want one")
            continue
        num = int(got[0])
        if phase not in want:
            errors.append(f"{rel}: carries `**Tracking:** #{num}`, and MIGRATED.jsonl maps "
                          f"no tracking issue for phase {phase}")
            continue
        if want[phase] != num:
            errors.append(f"{rel}: carries `**Tracking:** #{num}`, MIGRATED.jsonl says "
                          f"#{want[phase]}")
            continue
        seen.add(phase)
        if mirror is None:
            continue
        row = mirror.get(num)
        if row is None:
            errors.append(f"{rel}: its tracking issue #{num} is not in the issues mirror")
        else:
            if "C-tracking" not in row.get("labels", []):
                errors.append(f"{rel}: its tracking issue #{num} lacks the C-tracking label")
            if archived and row.get("state") == "OPEN":
                errors.append(f"{rel}: archived, and its tracking issue #{num} is still open")
    for phase in sorted(set(want) - seen):
        errors.append(f"MIGRATED.jsonl maps phase {phase} to #{want[phase]}, and no phase-"
                      f"{phase} doc carries `**Tracking:** #{want[phase]}`")
    if mirror is None and seen:
        notes.append("NOT VERIFIED: the tracking issues' C-tracking label and an archived "
                     "phase's closed issue (no issues mirror fetched here; "
                     "`git fetch origin issues-mirror`)")
    return errors, notes


def measure(root):
    """name -> (rel, unmarked ids, errors)."""
    return {name: (rel, *judge_doc(text, archived)) for name, rel, archived, text in phase_docs(root)}


def judge(root, mirror="load"):
    m = measure(root)
    if not m:
        return 1, ["found NO phase docs -- the gate would pass vacuously"]
    base = read_baseline(root)
    lines = []
    t_errors, t_notes = judge_tracking(root, phase_docs(root),
                                       load_mirror(root) if mirror == "load" else mirror)
    lines += [f"  {e}" for e in t_errors]
    for name in sorted(m):
        rel, unmarked, errors = m[name]
        for e in errors:
            lines.append(f"  {rel}: {e}")
        allowed = base.get(name, 0)
        if len(unmarked) > allowed:
            lines.append(
                f"  {rel}: {len(unmarked)} item(s) with no `- **Status:**` line "
                f"(baseline {allowed}): {', '.join(unmarked)}"
            )
    # A count below its baseline, or a baseline entry for a doc that is gone,
    # passes: lowering the baseline is a periodic `--update`, never a duty of
    # the PR that marked the items (see the module docstring).
    if lines:
        return 1, ["phase work items without a valid status line, or a Tracking line "
                   "that disagrees:"] + lines + [
            "Each `### W<n>` item carries one line: `- **Status:** OPEN`, "
            "`DONE (<when, PR>)`, `BLOCKED (<what>)` or `DROPPED (<why>)`. "
            "Mark DONE only what is done."
        ]
    total = sum(len(v[1]) for v in m.values())
    slack = sum(max(0, base.get(n, 0) - len(v[1])) for n, v in m.items())
    tail = f"; the baseline is {slack} above the tree (lower it with --update)" if slack else ""
    mapped = sum(1 for _, _, _, t in phase_docs(root) if TRACKING_RE.search(t))
    return 0, [f"OK -- {len(m)} phase doc(s), {mapped} mapped to a tracking issue; "
               f"{total} unmarked item(s) baselined{tail}."] + t_notes


def self_test():
    def tree(files):
        d = tempfile.mkdtemp(prefix="phase-status-selftest-")
        for rel, text in files.items():
            p = os.path.join(d, rel)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            with open(p, "w", encoding="utf8") as fh:
                fh.write(text)
        return d

    doc = "# Phase 901\n\n### W1 -- a\n\n{a}\n### W2 -- b\n\n{b}\n## Order\n\n- **Status:** OPEN\n"
    # Synthetic paths, built so a doc-reference scanner never reads them as
    # links into the real tree.
    active = os.path.join("docs", "roadmap", "phase-901" + "-x.md")
    archived = os.path.join("docs", "roadmap", "archived", "phase-901" + "-x.md")
    ok = "- **Status:** DONE (2026-11-12, #1)"
    cases = [
        ("both marked", {active: doc.format(a=ok, b="- **Status:** OPEN")}, 0),
        ("one unmarked, no baseline", {active: doc.format(a=ok, b="text")}, 1),
        ("one unmarked, baselined", {active: doc.format(a=ok, b="text"),
                                     BASELINE: "phase-901-x.md 1\n"}, 0),
        # One-directional: a doc that marked items since the baseline passes.
        ("baseline above the count", {active: doc.format(a=ok, b=ok),
                                      BASELINE: "phase-901-x.md 1\n"}, 0),
        ("count above the baseline", {active: doc.format(a="text", b="text"),
                                      BASELINE: "phase-901-x.md 1\n"}, 1),
        ("DONE with no parenthesis", {active: doc.format(a="- **Status:** DONE", b=ok)}, 1),
        ("unknown word", {active: doc.format(a="- **Status:** LANDED (x)", b=ok)}, 1),
        ("two status lines", {active: doc.format(a=ok + "\n" + ok, b=ok)}, 1),
        ("archived and OPEN", {archived: doc.format(a=ok, b="- **Status:** OPEN")}, 1),
        ("archived, all done", {archived: doc.format(a=ok, b="- **Status:** DROPPED (moved)")}, 0),
        ("archived keeps its baseline", {archived: doc.format(a=ok, b="text"),
                                         BASELINE: "phase-901-x.md 1\n"}, 0),
        ("stale baseline entry", {active: doc.format(a=ok, b=ok),
                                  BASELINE: "phase-999-gone.md 2\n"}, 0),
        # A status line after `## Order` belongs to no item.
        ("line outside any item", {active: doc.format(a=ok, b="text")}, 1),
    ]
    # Rule 4: a mapped doc (phase-596 W11e).
    mapped = "# Phase 901\n\n**Tracking:** #7\n\n### W1 -- a\n\n{a}\n### W2 -- b\n\ntext\n"
    mig = os.path.join("docs", "issues", "MIGRATED.jsonl")
    line7 = '{"phase": 901, "number": 7, "title": "t"}\n'
    item8 = '{"phase": 901, "item": "W1", "number": 8, "title": "w"}\n'
    cases += [
        ("mapped, no item status, matching line", {active: mapped.format(a="x"),
                                                   mig: line7 + item8}, 0),
        ("mapped, an item still carries a status line",
         {active: mapped.format(a=ok), mig: line7}, 1),
        ("mapped, an H item still carries a status line",
         {active: mapped.format(a="x").replace("### W2", "### H2") + "\n" + ok + "\n",
          mig: line7}, 1),
        ("mapped, the Tracking line disagrees", {active: mapped.format(a="x"),
                                                 mig: line7.replace("7,", "9,")}, 1),
        ("mapped, MIGRATED has only the work item's line",
         {active: mapped.format(a="x"), mig: item8}, 1),
        ("MIGRATED maps a phase no doc carries", {active: doc.format(a=ok, b=ok), mig: line7}, 1),
        ("archived mapped doc", {archived: mapped.format(a="x"), mig: line7}, 0),
    ]

    class FakeMirror:
        def __init__(self, rows):
            self.rows = rows

        def get(self, n):
            return self.rows.get(int(n))
    mirror_cases = [
        ("the mirror: an open C-tracking issue", {active: mapped.format(a="x"), mig: line7},
         FakeMirror({7: {"labels": ["C-tracking"], "state": "OPEN"}}), 0),
        ("the mirror: no C-tracking label", {active: mapped.format(a="x"), mig: line7},
         FakeMirror({7: {"labels": [], "state": "OPEN"}}), 1),
        ("the mirror: archived with the issue still open", {archived: mapped.format(a="x"), mig: line7},
         FakeMirror({7: {"labels": ["C-tracking"], "state": "OPEN"}}), 1),
        ("the mirror: archived with the issue closed", {archived: mapped.format(a="x"), mig: line7},
         FakeMirror({7: {"labels": ["C-tracking"], "state": "CLOSED"}}), 0),
    ]
    bad = 0
    for name, files, mirror, want in mirror_cases:
        got = judge(tree(files), mirror)[0]
        if got != want:
            print(f"  self-test FAIL: {name}: exit {got}, want {want}")
            bad += 1
    for name, files, want in cases:
        got = judge(tree(files), None)[0]
        if got != want:
            print(f"  self-test FAIL: {name}: exit {got}, want {want}")
            bad += 1
    if bad:
        print(f"check-phase-item-status self-test: {bad} of "
              f"{len(cases) + len(mirror_cases)} case(s) FAILED")
        return 1
    print(f"check-phase-item-status self-test: OK ({len(cases) + len(mirror_cases)} cases)")
    return 0


def main(argv):
    if self_test() != 0:
        return 1
    if "--report" in argv:
        for name, (rel, unmarked, errors) in sorted(measure(ROOT).items()):
            if unmarked or errors:
                print(f"{rel}: unmarked {', '.join(unmarked) or '-'}; errors {errors or '-'}")
        return 0
    if "--update" in argv:
        m = measure(ROOT)
        base = read_baseline(ROOT)
        exists = os.path.isfile(os.path.join(ROOT, BASELINE))
        grown = [n for n, v in m.items() if len(v[1]) > base.get(n, 0)]
        if exists and grown:
            print("refusing to RAISE the baseline; mark these instead: " + ", ".join(sorted(grown)),
                  file=sys.stderr)
            return 1
        with open(os.path.join(ROOT, BASELINE), "w", encoding="utf8") as fh:
            fh.write(
                "# Phase docs with work items that carry no `- **Status:**` line\n"
                "# (scripts/check-phase-item-status.py), by file name, so an archived doc\n"
                "# keeps its count. May only FALL. A new phase is never added here.\n"
            )
            for n in sorted(m):
                if m[n][1]:
                    fh.write(f"{n} {len(m[n][1])}\n")
        print("check-phase-item-status: baseline written")
        return 0
    rc, lines = judge(ROOT)
    stream = sys.stdout if rc == 0 else sys.stderr
    for i, line in enumerate(lines):
        print(f"check-phase-item-status: {line}" if i == 0 else line, file=stream)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
