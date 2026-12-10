#!/usr/bin/env python3
"""Every live RFC names what tracks its implementation; no new phase doc.

User ruling, 2026-12-11 (#6323): "RFC documents stay in the repository, and
all tracking moves to a GitHub tracking issue with sub-issues. No more phase
documents or phase numbers; old phase documents stay as history." So an RFC
names its tracking issue in `tracked-by: ["#N"]`, an older RFC's phase link
still counts, and a phase doc outside the frozen list
(`.config/phase-docs-frozen.txt`) is refused. The rest of this docstring is
the 2026-11-12 design the gate was built on, which still holds for the RFCs
that name a phase.

User ruling, 2026-11-12: "Ensure the implementation work for each design is
always be tracked by phase docs to maintain the progress and acceptance
status".

An RFC records a decision; a phase doc records the work that carries it out
and whether that work is done. RFC frontmatter has had an
`implements-tracked-by:` field for that link since the series began, but
nothing read it: 35 RFCs left it `[]`, 19 had no frontmatter at all, and six
named a phase that does not name the RFC back. So "is this design built yet?"
had no answer short of reading every phase doc.

Each RFC in `docs/design/` whose status is not Superseded must:

1. carry frontmatter;
2. either name a GitHub tracking issue in `tracked-by:` (`#N`; the issue
   itself is not looked up, since the gate runs offline), or name at least
   one phase in `implements-tracked-by:` (`phase-NNN` or
   a phase slug), where every named phase exists, active or archived, and
   names the RFC back (`RFC-NNNN`, `RFC NNNN`, or a link to
   `design/NNNN-...`); OR state `implementation: none -- <reason>` for an
   RFC with nothing to build (a reference or an analysis), with a non-empty
   reason.

A RATCHET, so the gate lands green on today's tree: the RFCs that fail today
are listed in `.config/rfc-phase-tracking-baseline.txt` with the reason they
fail. A new RFC is never baselined. A baselined RFC that now passes fails the
gate until its line is removed (`--update` rewrites the file), so the list can
only shrink.

A phase doc may be MAPPED (phase-596 W11e: a `**Tracking:** #N` line under
its title, no item status lines) or not; both count the same. The back-link
is read with every work item's status line removed (`phase_doc`), because
the migration strips those lines: a link that lived only there would pass
today and fail the day the doc is rewritten.

A self-test runs on every invocation, over a synthetic tree.

    check-rfc-phase-tracking.py              # the gate
    check-rfc-phase-tracking.py --update     # rewrite the baseline (shrink only)
    check-rfc-phase-tracking.py --report     # every RFC and its phases
"""

import glob
import os
import re
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
import phase_doc  # noqa: E402 -- a mapped phase doc's shape (phase-596 W11f)
BASELINE = os.path.join(".config", "rfc-phase-tracking-baseline.txt")
# Every phase doc that existed when phase docs were frozen (#6323), by file
# name, so archiving one (a move) still matches. It may only shrink.
FROZEN = os.path.join(".config", "phase-docs-frozen.txt")
ISSUE_REF_RE = re.compile(r"#(\d+)")

FM_RE = re.compile(r"\A---\n(.*?)\n---\n", re.S)
PHASE_REF_RE = re.compile(r"phase-(\d+)")
NONE_RE = re.compile(r"^implementation:\s*none\b\s*(?:--|—|-|:)?\s*(.*)$", re.M)


def field(fm, name):
    m = re.search(r"^%s:\s*(.*)$" % re.escape(name), fm, re.M)
    return m.group(1).strip() if m else None


def names_rfc(text, num):
    n = int(num)
    return bool(
        re.search(r"RFC[- ]0*%d\b" % n, text)
        or re.search(r"design/(?:archived/)?%s-" % num, text)
        or re.search(r"(?<![\w/])%s-[a-z][\w-]*\.md" % num, text)
    )


def phase_index(root):
    """phase number -> list of (relative path, text), active and archived."""
    idx = {}
    for pat in ("docs/roadmap/phase-*.md", "docs/roadmap/archived/phase-*.md"):
        for p in glob.glob(os.path.join(root, pat)):
            m = re.match(r"phase-(\d+)", os.path.basename(p))
            if not m:
                continue
            with open(p, encoding="utf8", errors="replace") as fh:
                # The prose a mapped doc keeps: status lines are migrated away.
                idx.setdefault(str(int(m.group(1))), []).append(
                    (os.path.relpath(p, root), phase_doc.strip_item_status(fh.read())[0])
                )
    return idx


def verdict(num, text, phases):
    """None when the RFC is tracked (or superseded), else the reason it is not."""
    if num == "0000":
        return None  # the template, not an RFC
    m = FM_RE.match(text)
    if not m:
        if re.search(r"\*\*Status:\*\*\s*Superseded", text):
            return None
        return "no frontmatter"
    fm = m.group(1)
    status = (field(fm, "status") or "").strip().strip('"')
    if status.lower().startswith("superseded"):
        return None
    none = NONE_RE.search(fm)
    if none:
        if not none.group(1).strip():
            return "`implementation: none` with no reason"
        return None
    issues = field(fm, "tracked-by")
    if issues is not None and ISSUE_REF_RE.search(issues):
        return None
    tracked = field(fm, "implements-tracked-by")
    if tracked is None:
        if issues is not None:
            return "`tracked-by:` names no tracking issue"
        return "no `tracked-by:` field"
    refs = sorted(set(PHASE_REF_RE.findall(tracked)), key=int)
    if not refs:
        return "`implements-tracked-by:` names no phase"
    for ref in refs:
        docs = phases.get(str(int(ref)))
        if not docs:
            return f"phase-{ref} does not exist"
        if not any(names_rfc(t, num) for _, t in docs):
            return f"phase-{ref} does not name RFC-{num} back"
    return None


def rfcs(root):
    out = []
    for p in sorted(glob.glob(os.path.join(root, "docs/design/[0-9][0-9][0-9][0-9]-*.md"))):
        with open(p, encoding="utf8", errors="replace") as fh:
            out.append((os.path.basename(p)[:4], os.path.relpath(p, root), fh.read()))
    return out


def problems(root):
    phases = phase_index(root)
    found = {}
    for num, _rel, text in rfcs(root):
        why = verdict(num, text, phases)
        if why:
            found[num] = why
    return found


def phase_docs(root):
    """File names of every phase doc, active and archived."""
    out = set()
    for pat in ("docs/roadmap/phase-*.md", "docs/roadmap/archived/phase-*.md"):
        out.update(os.path.basename(p) for p in glob.glob(os.path.join(root, pat)))
    return out


def read_frozen(root):
    path = os.path.join(root, FROZEN)
    if not os.path.isfile(path):
        return None
    with open(path, encoding="utf8") as fh:
        return {l.split("#", 1)[0].strip() for l in fh} - {""}


def write_frozen(root, names):
    with open(os.path.join(root, FROZEN), "w", encoding="utf8") as fh:
        fh.write(
            "# Phase docs, frozen as history (scripts/check-rfc-phase-tracking.py).\n"
            "# No phase doc outside this list may exist: new work is a GitHub\n"
            "# tracking issue with sub-issues. May only SHRINK (--update).\n"
        )
        for n in sorted(names):
            fh.write(n + "\n")


def read_baseline(root):
    path = os.path.join(root, BASELINE)
    out = {}
    if not os.path.isfile(path):
        return out
    with open(path, encoding="utf8") as fh:
        for line in fh:
            line = line.split("#", 1)[0].strip()
            if line:
                num, _, why = line.partition(" ")
                out[num] = why.strip()
    return out


def write_baseline(root, found):
    with open(os.path.join(root, BASELINE), "w", encoding="utf8") as fh:
        fh.write(
            "# RFCs not yet tracked by a phase doc (scripts/check-rfc-phase-tracking.py).\n"
            "# May only SHRINK. Fix an RFC, then remove its line (or run the\n"
            "# script with --update). A new RFC is never added here.\n"
        )
        for num in sorted(found):
            fh.write(f"{num} {found[num]}\n")


def judge(root):
    """(exit code, message lines)."""
    found = problems(root)
    base = read_baseline(root)
    if not rfcs(root):
        return 1, ["found NO RFCs under docs/design -- the gate would pass vacuously"]
    new = {n: w for n, w in found.items() if n not in base}
    stale = sorted(n for n in base if n not in found)
    lines = []
    frozen = read_frozen(root)
    if frozen is not None:
        added = sorted(phase_docs(root) - frozen)
        if added:
            lines.append(f"{len(added)} new phase doc(s); phase docs are frozen history:")
            lines += [f"  {n}" for n in added]
            lines.append(
                "Track the work in a GitHub `C-tracking` issue with sub-issues, "
                "and name it in the RFC's `tracked-by:`."
            )
    if new:
        lines.append(f"{len(new)} RFC(s) not tracked by a phase doc:")
        for n in sorted(new):
            lines.append(f"  RFC-{n}: {new[n]}")
        lines.append(
            "Name the GitHub tracking issue that carries the work in "
            "`tracked-by: [\"#N\"]`, or state "
            "`implementation: none -- <reason>` for an RFC with nothing to build."
        )
    if stale:
        lines.append(f"{len(stale)} baseline entr(y/ies) now pass -- remove them (--update):")
        lines += [f"  RFC-{n}" for n in stale]
    if lines:
        return 1, lines
    return 0, [f"OK -- {len(rfcs(root)) - len(found)} RFC(s) pass, {len(found)} baselined; "
               f"no phase doc outside the frozen list."]


def self_test():
    # One scratch root for every tree below, removed when it is collected
    # (or at exit, if an assertion ends the run first).
    scratch = tempfile.TemporaryDirectory(prefix="rfc-phase-selftest-")

    def tree(files):
        d = tempfile.mkdtemp(dir=scratch.name)
        for rel, text in files.items():
            p = os.path.join(d, rel)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            with open(p, "w", encoding="utf8") as fh:
                fh.write(text)
        return d

    # Synthetic paths, built so a doc-reference scanner never reads them as
    # links into the real tree.
    RFC_PATH = os.path.join("docs", "design", "0901" + "-x.md")
    PHASE_PATH = os.path.join("docs", "roadmap", "phase-901" + "-x.md")
    ARCHIVED_PATH = os.path.join("docs", "roadmap", "archived", "phase-901" + "-x.md")

    def rfc(extra, status="Draft"):
        return f"---\nrfc: 0901\ntitle: \"t\"\nstatus: {status}\n{extra}---\n\n# body\n"

    phase_ok = "# Phase 901\n\nImplements [RFC-0901](../design/0901-x.md).\n"
    phase_silent = "# Phase 901\n\nNothing about the design.\n"
    # phase-596 W11e: a mapped doc (Tracking line, no item status lines).
    phase_mapped = ("# Phase 901\n\n**Tracking:** #7\n\nImplements RFC-0901.\n\n"
                    "### W1 -- a\n\nwork\n")
    # The only back-link sits in an item status line, which the migration strips.
    phase_status_only = ("# Phase 901\n\n### W1 -- a\n\n"
                         "- **Status:** DONE (2026-12-01, RFC-0901 D2)\n")
    # Same, under a lettered item that is not `W` (phase-512's `### H2`): the
    # migration strips every lettered item's status line, so this must fail too.
    phase_status_only_h = ("# Phase 901\n\n### H2 -- a\n\n"
                           "- **Status:** DONE (2026-12-01, RFC-0901 D2)\n")
    cases = [
        ("tracked", {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"),
                     PHASE_PATH: phase_ok}, None),
        ("tracked by an archived phase", {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"),
                     ARCHIVED_PATH: phase_ok}, None),
        ("tracked by a mapped phase", {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"),
                     PHASE_PATH: phase_mapped}, None),
        ("tracked by an archived mapped phase",
         {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"), ARCHIVED_PATH: phase_mapped}, None),
        ("back-link only in an item status line",
         {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"), PHASE_PATH: phase_status_only},
         "does not name RFC-0901 back"),
        ("back-link only in an H item's status line",
         {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"), PHASE_PATH: phase_status_only_h},
         "does not name RFC-0901 back"),
        ("empty list", {RFC_PATH: rfc("implements-tracked-by: []\n")}, "names no phase"),
        ("no field", {RFC_PATH: rfc("")}, "no `tracked-by:` field"),
        ("missing phase", {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n")}, "does not exist"),
        ("no back-link", {RFC_PATH: rfc("implements-tracked-by: [phase-901]\n"),
                          PHASE_PATH: phase_silent}, "does not name RFC-0901 back"),
        ("tracked by an issue", {RFC_PATH: rfc('tracked-by: ["#6300"]\n')}, None),
        ("an issue beside an old phase link",
         {RFC_PATH: rfc('tracked-by: ["#6300"]\nimplements-tracked-by: [phase-901]\n'),
          PHASE_PATH: phase_silent}, None),
        ("tracked-by empty", {RFC_PATH: rfc("tracked-by: []\n")}, "names no tracking issue"),
        ("none with reason", {RFC_PATH: rfc("implements-tracked-by: []\nimplementation: none -- an analysis\n")}, None),
        ("none without reason", {RFC_PATH: rfc("implementation: none\n")}, "no reason"),
        ("superseded", {RFC_PATH: rfc("implements-tracked-by: []\n", "Superseded")}, None),
        ("no frontmatter", {RFC_PATH: "# RFC-0901\n\n**Status:** Draft\n"}, "no frontmatter"),
    ]
    bad = 0
    for name, files, want in cases:
        got = problems(tree(files)).get("0901")
        if (want is None) != (got is None) or (want and want not in got):
            print(f"  self-test FAIL: {name}: got {got!r}, want {want!r}")
            bad += 1
    # The ratchet: a baselined failure passes, a new one fails, a stale entry fails.
    failing = {RFC_PATH: rfc("implements-tracked-by: []\n")}
    d = tree(dict(failing, **{BASELINE: "0901 names no phase\n"}))
    if judge(d)[0] != 0:
        print("  self-test FAIL: a baselined RFC did not pass")
        bad += 1
    if judge(tree(failing))[0] != 1:
        print("  self-test FAIL: an unbaselined failing RFC passed")
        bad += 1
    d = tree({RFC_PATH: rfc("implementation: none -- ref\n"),
              BASELINE: "0901 names no phase\n"})
    if judge(d)[0] != 1:
        print("  self-test FAIL: a stale baseline entry passed")
        bad += 1
    # The phase-doc freeze: a listed doc passes, an archived move passes, a
    # new one fails.
    ok_rfc = {RFC_PATH: rfc("implementation: none -- ref\n")}
    frozen = "phase-901" + "-x.md\n"
    if judge(tree(dict(ok_rfc, **{PHASE_PATH: phase_ok, FROZEN: frozen})))[0] != 0:
        print("  self-test FAIL: a frozen phase doc was refused")
        bad += 1
    if judge(tree(dict(ok_rfc, **{ARCHIVED_PATH: phase_ok, FROZEN: frozen})))[0] != 0:
        print("  self-test FAIL: an archived frozen phase doc was refused")
        bad += 1
    if judge(tree(dict(ok_rfc, **{PHASE_PATH: phase_ok, FROZEN: "# none\n"})))[0] != 1:
        print("  self-test FAIL: a new phase doc passed")
        bad += 1
    total = len(cases) + 6
    if bad:
        print(f"check-rfc-phase-tracking self-test: {bad} of {total} case(s) FAILED")
        return 1
    print(f"check-rfc-phase-tracking self-test: OK ({total} cases)")
    return 0


def main(argv):
    if self_test() != 0:
        return 1
    if "--report" in argv:
        phases = phase_index(ROOT)
        for num, _rel, text in rfcs(ROOT):
            print(f"RFC-{num}: {verdict(num, text, phases) or 'ok'}")
        return 0
    if "--update" in argv:
        found = problems(ROOT)
        base = read_baseline(ROOT)
        grown = sorted(n for n in found if n not in base)
        if grown and os.path.isfile(os.path.join(ROOT, BASELINE)):
            print("refusing to GROW the baseline; fix these instead: "
                  + ", ".join(f"RFC-{n}" for n in grown), file=sys.stderr)
            return 1
        write_baseline(ROOT, found)
        docs = phase_docs(ROOT)
        frozen = read_frozen(ROOT)
        if frozen is not None and docs - frozen:
            print("refusing to GROW the frozen phase-doc list: "
                  + ", ".join(sorted(docs - frozen)), file=sys.stderr)
            return 1
        write_frozen(ROOT, docs)
        print(f"check-rfc-phase-tracking: baseline written, {len(found)} RFC(s); "
              f"{len(docs)} frozen phase doc(s)")
        return 0
    rc, lines = judge(ROOT)
    stream = sys.stdout if rc == 0 else sys.stderr
    for line in lines:
        print(f"check-rfc-phase-tracking: {line}" if line is lines[0] else line, file=stream)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
