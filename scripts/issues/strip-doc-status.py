#!/usr/bin/env python3
"""Replace a MAPPED phase doc's prose status with one pointer to its tracking issue.

User ruling 2026-12-02: once a phase moves to a GitHub tracking issue, that
issue is the ONLY live status. `migrate-docs.py` removes the per-item
`- **Status:**` lines; the manager's ruling of 2026-12-10 extends that to
bold prose status. A dated "**Status (...)**" paragraph is a live status that
goes stale the day after it is written.

In a doc with a `**Tracking:** #N` line:

- Under the title (doc level): the first status paragraph becomes
  `Progress: see the tracking issue #N`. Later dated status paragraphs are a
  progress log and are dropped, except one that records a DECISION (a ruling,
  an approval, a choice, a deferral or a drop by the user or the maintainer):
  that one becomes `History (<date>): <its text>`, so the decision survives
  and nothing reads as current.
- A mapped doc with no status paragraph gets the pointer under its Tracking
  line.
- In every paragraph that opens with the bold status head
  (`**Status (...). <summary>.**` or `**Status: DONE (...).**`), the head goes
  and the rest of the paragraph stays. That rest is usually the doc's own
  description ("Implements RFC-...", "Opened by ...").
- A head that is all of its paragraph is dropped entirely; if it records a
  decision, its decision clauses are kept as a History note.

    strip-doc-status.py [--apply] [FILE...]    # default: every mapped doc
    strip-doc-status.py --self-test

`check-phase-item-status` refuses a `**Status` line in a mapped doc, so the
result is held.
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import git_grep  # noqa: E402 -- a failed search raises, never reads as "no match"
import phase_doc  # noqa: E402

HEAD_RE = re.compile(r"^\*\*Status\b")
# The bold head: `**Status ... **` up to the first closing `**` that ends it,
# or `**Status**: ...` (a one-line field).
BOLD_HEAD_RE = re.compile(r"^\*\*Status\b(?:[^*]|\*(?!\*))*\*\*:?\s*", re.S)
FIELD_RE = re.compile(r"^\*\*Status\*\*:.*$")
DATE_RE = re.compile(r"\((\d{4}-\d{2}-\d{2})")
DECISION_RE = re.compile(
    r"\b(ruled|ruling|approved|approval|accepted|chose|decided|deferred|dropped by|"
    r"closed every|moved to|split out|not supported)\b", re.I)


def paragraphs(text: str) -> list[str]:
    return text.split("\n\n")


def decision_clauses(head: str) -> str:
    """The clauses of a status head that record a decision, or ''."""
    body = re.sub(r"^\*\*Status\b[^.)]*\)?\.?\s*", "", head).strip().strip("*").strip()
    parts = re.split(r"(?<=[.;])\s+", body)
    keep = [p.strip(" ;") for p in parts if DECISION_RE.search(p)]
    return " ".join(keep).strip()


def strip(text: str) -> tuple[str, int]:
    """(new text, paragraphs changed)."""
    nums = phase_doc.tracking(text)
    if not nums:
        return text, 0
    n = nums[0]
    pointer = phase_doc.PROGRESS_LINE.format(n=n)
    paras = paragraphs(text)
    first_section = next((i for i, p in enumerate(paras) if p.startswith("## ")), len(paras))
    out, changed, pointed = [], 0, False
    for i, p in enumerate(paras):
        if not HEAD_RE.match(p):
            out.append(p)
            continue
        changed += 1
        date = (DATE_RE.search(p.split("\n", 1)[0]) or [None, ""])[1]
        if FIELD_RE.match(p.split("\n", 1)[0]):
            rest = p.split("\n", 1)[1] if "\n" in p else ""
            head, tail = p.split("\n", 1)[0], rest.strip()
        else:
            m = BOLD_HEAD_RE.match(p)
            head = m.group(0) if m else p
            tail = p[len(head):].strip() if m else ""
        doc_level = i < first_section
        if doc_level and not pointed:
            out.append(pointer)
            pointed = True
            if tail:
                out.append(tail)
            else:
                d = decision_clauses(head)
                if d:
                    out.append(f"History ({date}): {d}" if date else f"History: {d}")
            continue
        if doc_level:
            # A later entry of the dated progress log.
            whole = (head + " " + tail).strip()
            if DECISION_RE.search(whole):
                plain = re.sub(r"^\*\*Status\b[^.)]*\)?\.?\s*", "", head).replace("**", "").strip()
                note = (plain + (" " + tail if tail else "")).strip()
                out.append(f"History ({date}): {note}" if date else f"History: {note}")
            continue
        # Inside a section: drop the head, keep the paragraph's own text.
        if tail:
            out.append(tail)
        else:
            d = decision_clauses(head)
            if d:
                out.append(f"History ({date}): {d}" if date else f"History: {d}")
    new = "\n\n".join(out)
    if not pointed and not phase_doc.PROGRESS_RE.search(new):
        # No status paragraph to replace: the pointer goes under the Tracking line.
        m = phase_doc.TRACKING_RE.search(new)
        eol = new.index("\n", m.start()) if "\n" in new[m.start():] else len(new)
        new = new[:eol] + "\n\n" + pointer + new[eol:]
        changed += 1
    return new, changed


def mapped_docs() -> list[Path]:
    return [ROOT / f for f in git_grep.lines(["-l", r"^\*\*Tracking:\*\*", "--", "docs/roadmap/*.md"], ROOT)]


def self_test() -> int:
    PTR = lambda n: phase_doc.PROGRESS_LINE.format(n=n)  # noqa: E731
    fails = 0

    def case(label, got, want):
        nonlocal fails
        ok = got == want
        print(f"  {'ok  ' if ok else 'FAIL'} {label}")
        if not ok:
            print(f"       got:  {got!r}\n       want: {want!r}")
            fails += 1

    doc = ("# Phase 9\n\n**Tracking:** #77\n\n"
           "**Status (2026-12-01). OPEN: W1 done.** Implements RFC-0001.\n\n"
           "**Status (2026-11-20). W2 ruled by the user: option B.** Measured 3 ms.\n\n"
           "**Status (2026-11-10). W1 started.**\n\n"
           "## W1\n\n**Status: DONE (2026-11-15).** The fix is #12.\n\n"
           "**Status: DONE (2026-11-16).**\n")
    new, n = strip(doc)
    case("doc-level head becomes the pointer; its description stays",
         PTR(77) + "\n\nImplements RFC-0001." in new, True)
    case("a later dated entry that records a decision is a History note",
         "History (2026-11-20): W2 ruled by the user: option B. Measured 3 ms." in new, True)
    case("a later dated entry that is progress only is dropped", "W1 started" in new, False)
    case("an in-section head goes, its text stays", "\n\nThe fix is #12." in new, True)
    case("no `**Status` line survives", any(HEAD_RE.match(p) for p in new.split("\n")), False)
    case("five paragraphs changed", n, 5)
    case("a mapped doc with no status gets the pointer under its Tracking line",
         strip("# P\n\n**Tracking:** #5\n\nText.\n")[0],
         "# P\n\n**Tracking:** #5\n\n" + PTR(5) + "\n\nText.\n")
    case("an unmapped doc is untouched", strip("# P\n\n**Status (x). y.**\n")[1], 0)
    case("a one-line field is replaced",
         strip("# P\n\n**Tracking:** #5\n\n**Status**: In Progress (17.10 remaining)\n\n## A\n")[0],
         "# P\n\n**Tracking:** #5\n\n" + PTR(5) + "\n\n## A\n")
    new2, _ = strip(new)
    case("idempotent", new2, new)
    print(f"strip-doc-status self-test: {'OK' if not fails else 'FAILED'}")
    return 1 if fails else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--apply", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("files", nargs="*")
    a = ap.parse_args()
    if self_test() != 0:
        return 1
    if a.self_test:
        return 0
    files = [Path(f).resolve() for f in a.files] or mapped_docs()
    total = 0
    for f in files:
        text = f.read_text()
        new, n = strip(text)
        if not n:
            continue
        total += n
        print(f"{f.relative_to(ROOT)}: {n} status paragraph(s)")
        if a.apply:
            f.write_text(new)
    print(f"{'changed' if a.apply else 'would change'} {total} paragraph(s) in {len(files)} doc(s) scanned")
    return 0


if __name__ == "__main__":
    sys.exit(main())
