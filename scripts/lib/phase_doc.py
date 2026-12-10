"""The shape of a phase doc, before and after phase-596 W11e: ONE spelling.

A phase doc is either UNMAPPED (its work items carry `- **Status:**` lines)
or MAPPED: its phase moved to a GitHub tracking issue, so it carries

    **Tracking:** #N

under its title, its work items carry NO status line, and
docs/issues/MIGRATED.jsonl has a `{"phase": P, "number": N}` line for it
(a work item's line also names an `item`, and is not a phase's).

Every gate that reads a phase doc asks this module which shape it has; none
spells the Tracking line itself (check-phase-item-status holds the rules,
check-rfc-phase-tracking and check-issue-phase-links read the shape).
`scripts/issues/migrate-docs.py` still spells its own copy of the Tracking
regex and the status-line strip; it should import these.
Moved here from check-phase-item-status.py, phase-596 W11f.
"""

from __future__ import annotations

import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

TRACKING_RE = re.compile(r"^\*\*Tracking:\*\* #(\d+)\s*$", re.M)
# In a MAPPED doc every lettered item the migration read (phase-512's `H2`,
# not only `W`) must have lost its status line; migrate-docs strips them all.
MAPPED_ITEM_RE = re.compile(r"^### ([A-Z]\d+[a-z]?)\b.*$", re.M)
NEXT_RE = re.compile(r"^#{2,3} ", re.M)
ANY_STATUS_RE = re.compile(r"^- \*\*Status:\*\*", re.M)
STATUS_LINE_RE = re.compile(r"^- \*\*Status:\*\* .*\n", re.M)
PHASE_RE = re.compile(r"^phase-(\d+)")
MIGRATED = os.path.join("docs", "issues", "MIGRATED.jsonl")


def items(text, rx=MAPPED_ITEM_RE):
    """[(item id, section text)] in document order; a section runs to the
    next `##` or `###` heading."""
    out = []
    for m in rx.finditer(text):
        start = m.end()
        nxt = NEXT_RE.search(text, start)
        out.append((m.group(1), text[start: nxt.start() if nxt else len(text)]))
    return out


def tracking(text):
    """The issue numbers of every `**Tracking:** #N` line, as ints."""
    return [int(n) for n in TRACKING_RE.findall(text)]


def is_mapped(text):
    """True when the doc carries a Tracking line (its phase moved, W11e)."""
    return bool(TRACKING_RE.search(text))


def phase_of(name):
    """The phase number of a doc file name (`phase-596-x.md` -> 596), or None."""
    m = PHASE_RE.match(os.path.basename(name))
    return int(m.group(1)) if m else None


def mapped_item_errors(text):
    """Errors for a MAPPED doc's items: any that still carries a status line."""
    errors = []
    for wid, body in items(text, MAPPED_ITEM_RE):
        if ANY_STATUS_RE.search(body):
            errors.append(f"{wid}: a status line in a doc with a Tracking line; the "
                          f"tracking issue is the live status, so drop the line")
    return errors


# A mapped doc's doc-level pointer (manager ruling 2026-12-10, extending the
# user's 2026-12-02 ruling): ONE fixed line under the Tracking line, and no
# prose status anywhere, bold (`**Status (...)...**`, `**Status**: ...`) or
# plain (`Status: ...`, `Status (...), kept for history: ...`). A dated status
# paragraph is a live status that goes stale; a decision it recorded is kept
# as `History (<date>): ...`. `scripts/issues/strip-doc-status.py` does the
# rewrite.
PROGRESS_LINE = "Progress: see the tracking issue #{n}"
PROGRESS_RE = re.compile(r"^Progress: see the tracking issue #(\d+)\s*$", re.M)
PROSE_STATUS_RE = re.compile(r"^(?:\*\*)?Status\b.*$", re.M)


def mapped_doc_errors(text):
    """Errors for a MAPPED doc's prose: a status paragraph, or a Progress line
    that is missing or names another issue than the Tracking line."""
    errors = []
    for m in PROSE_STATUS_RE.finditer(text):
        line = text.count("\n", 0, m.start()) + 1
        errors.append(f"line {line}: a prose status (`{m.group(0)[:40]}`) in a doc with a "
                      f"Tracking line; the tracking issue is the live status, so replace it "
                      f"(a decision it records stays as `History (<date>): ...`; "
                      f"scripts/issues/strip-doc-status.py does the rewrite)")
    want = tracking(text)
    have = [int(n) for n in PROGRESS_RE.findall(text)]
    if want and have != want[:1]:
        errors.append(f"wants exactly one line `{PROGRESS_LINE.format(n=want[0])}`, "
                      f"has {len(have)}" + (f" naming #{', #'.join(map(str, have))}" if have else ""))
    return errors


def strip_item_status(text):
    """(text with every work item's `- **Status:**` line removed, how many).

    What `scripts/issues/migrate-docs.py --apply` does to a mapped doc. A gate
    that reads a phase doc's PROSE asks the stripped text, so its verdict is
    the same before and after the migration rewrites the doc.
    """
    out, pos, n = [], 0, 0
    for m in MAPPED_ITEM_RE.finditer(text):
        start = m.end()
        nxt = NEXT_RE.search(text, start)
        end = nxt.start() if nxt else len(text)
        out.append(text[pos:start])
        body, k = STATUS_LINE_RE.subn("", text[start:end])
        out.append(body)
        n += k
        pos = end
    out.append(text[pos:])
    return "".join(out), n


def read_tracking(root=ROOT):
    """{phase: tracking issue number} from MIGRATED.jsonl's phase lines."""
    out = {}
    path = os.path.join(root, MIGRATED)
    if os.path.isfile(path):
        with open(path, encoding="utf8") as fh:
            for line in fh:
                if line.strip():
                    d = json.loads(line)
                    if "phase" in d and "item" not in d and "old" not in d:
                        out[int(d["phase"])] = int(d["number"])
    return out


def load_mirror(root=ROOT):
    """The last fetched issues mirror, or None (never fetches)."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    try:
        import issues_mirror
        m = issues_mirror.load(root, fetch=False)
    except Exception:  # noqa: BLE001 -- any failure to read is "not verified"
        return None
    return m if m.ok else None


def judge_tracking(root, docs, mirror):
    """(errors, notes) for the Tracking rule over [(name, rel, archived, text)].

    A doc's Tracking line matches MIGRATED.jsonl's line for its phase; every
    phase MIGRATED.jsonl maps has a doc carrying it. With a mirror, the
    tracking issue carries `C-tracking`, and an ARCHIVED doc's is closed;
    without one those two are NOT VERIFIED (a note), never failed.
    """
    errors, notes = [], []
    want = read_tracking(root)
    seen = set()
    for name, rel, archived, text in docs:
        got = tracking(text)
        if not got:
            continue
        phase = phase_of(name)
        if len(got) > 1:
            errors.append(f"{rel}: {len(got)} Tracking lines, want one")
            continue
        num = got[0]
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
