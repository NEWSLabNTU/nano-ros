#!/usr/bin/env python3
"""phase-596 W11e -- the in-repo half of the migration, after the issues exist.

migrate-create.py makes the GitHub issues and records each in
docs/issues/MIGRATED.jsonl. This script then makes the tree say so, in the
same pull request, so no open file and no second live status is left
behind (user ruling, 2026-12-02: the tracking issue is the only live status):

  - each migrated issue file moves to docs/issues/archived/, its frontmatter
    `status:` becoming `migrated` with `migrated_to: <the issue's URL>`
    (check-archived-issue-status accepts exactly that pair);
  - each phase doc whose tracking issue was made or kept gains
    `**Tracking:** #N` on the line after its `# ` title, and its work items
    lose their `- **Status:**` lines. The doc keeps its design text, so the
    doc and the issue can never disagree about status.

Which doc is a phase's comes from the PLAN (each tracking record's `source`),
never from a file-name glob: a phase number may have several docs. A tracking
line in MIGRATED.jsonl whose record the plan lacks is refused.

Idempotent: a moved file, a present Tracking line and an item with no
Status line are each left as they are. It reads and writes only the tree;
it never calls GitHub.

check-phase-item-status.py holds the result: a mapped doc (one with a
Tracking line) carries no item Status line, and its Tracking line matches
MIGRATED.jsonl's line for its phase.

    migrate-docs.py plan.jsonl                 # dry run: what would change
    migrate-docs.py plan.jsonl --apply         # move and rewrite (then `git add`)
    migrate-docs.py --self-test
"""
from __future__ import annotations

import json
import os
import posixpath
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
import repo_identity  # noqa: E402

REPO_URL = repo_identity.home_url()
STATUS_LINE = re.compile(r"^- \*\*Status:\*\* .*\n", re.M)
# any lettered item the plan reads (`W3`, phase-512's `H2`), not W alone
ITEM = re.compile(r"^### [A-Z]\d+[a-z]?\b.*$", re.M)
NEXT = re.compile(r"^#{2,3} ", re.M)
TRACKING = re.compile(r"^\*\*Tracking:\*\* #(\d+)\s*$", re.M)
TITLE = re.compile(r"^# .*\n", re.M)
FM_STATUS = re.compile(r"^status:\s*\S+\s*$", re.M)



# A markdown link target: `](target)` or `](target "title")`.
LINK = re.compile(r"\]\(([^)\s]+)((?:\s+\"[^\"]*\")?)\)")


def relink(text: str, old_dir: str, new_dir: str, moved: dict[str, str]) -> str:
    """Rebase every RELATIVE link of a file moved from `old_dir` to `new_dir`
    (repo-relative directories), so each still names what it named. A target
    that moves in the same run (`moved`: old repo path -> new) follows it.
    URLs, in-page anchors and absolute paths are left alone. Without this the
    68 files archived on 2026-12-10 gained 48 dead links (`../roadmap/x.md`
    from docs/issues/archived/ is docs/issues/roadmap/x.md)."""
    def fix(m: re.Match) -> str:
        target, title = m.group(1), m.group(2)
        if re.match(r"[a-z][a-z0-9+.-]*:", target) or target.startswith(("#", "/")):
            return m.group(0)
        path, frag = (target.split("#", 1) + [""])[:2]
        if not path:
            return m.group(0)
        was = posixpath.normpath(posixpath.join(old_dir, path))
        now = moved.get(was, was)
        rel = posixpath.relpath(now, new_dir)
        return f"]({rel}{'#' + frag if frag else ''}{title})"
    return LINK.sub(fix, text)


def read_migrated(path: Path) -> tuple[dict[str, int], dict[int, int]]:
    """({old id: number}, {phase: tracking number}); work-item lines skipped."""
    issues, phases = {}, {}
    if path.is_file():
        for ln in path.read_text(encoding="utf-8").splitlines():
            if not ln.strip():
                continue
            d = json.loads(ln)
            if "old" in d:
                issues[d["old"]] = int(d["number"])
            elif "phase" in d and "item" not in d:
                phases[int(d["phase"])] = int(d["number"])
    return issues, phases


def strip_item_status(text: str) -> tuple[str, int]:
    """The text with every work item's `- **Status:**` line removed, and how many."""
    out, pos, n = [], 0, 0
    for m in ITEM.finditer(text):
        start = m.end()
        nxt = NEXT.search(text, start)
        end = nxt.start() if nxt else len(text)
        out.append(text[pos:start])
        body, k = STATUS_LINE.subn("", text[start:end])
        out.append(body)
        n += k
        pos = end
    out.append(text[pos:])
    return "".join(out), n


def add_tracking(text: str, number: int) -> tuple[str, str]:
    """(text, what happened): `added`, `present`, or a refusal reason."""
    have = TRACKING.findall(text)
    if have:
        return (text, "present") if have == [str(number)] else \
            (text, f"carries `**Tracking:** #{', #'.join(have)}`, not #{number}")
    m = TITLE.search(text)
    if not m:
        return text, "has no `# ` title line to put the Tracking line under"
    # The Tracking line and the doc-level pointer the gate wants beside it
    # (phase_doc.PROGRESS_LINE); a prose status the doc still carries is left
    # to scripts/issues/strip-doc-status.py, which keeps a decision as History.
    return (text[:m.end()] + f"\n**Tracking:** #{number}\n\n"
            + f"Progress: see the tracking issue #{number}\n" + text[m.end():]), "added"


def migrate_issue_file(text: str, number: int, repo_url: str = REPO_URL) -> str:
    fm_end = text.find("\n---", 4) if text.startswith("---\n") else -1
    if fm_end < 0:
        raise ValueError("no YAML frontmatter")
    fm = text[:fm_end]
    fm = FM_STATUS.sub("status: migrated", fm, count=1) if FM_STATUS.search(fm) \
        else fm + "\nstatus: migrated"
    if "\nmigrated_to:" not in fm:
        fm += f"\nmigrated_to: {repo_url}/issues/{number}"
    return fm + text[fm_end:]


def plan_docs(plan: list[dict], phases: dict[int, int],
              root: Path = ROOT) -> tuple[dict[str, int], list[str]]:
    """({doc path: tracking number}, problems).

    A phase the plan names no doc for is fine when its doc already carries
    that `**Tracking:** #N` line: migrate-plan skips a mapped doc, so every
    later sweep sees only the phases it has not mapped yet."""
    docs, problems = {}, []
    by_phase = {}
    for r in plan:
        if r.get("kind") == "tracking":
            by_phase.setdefault(int(r["phase"]), []).append(r.get("source"))
    for phase, number in sorted(phases.items()):
        srcs = [s for s in by_phase.get(phase, []) if s]
        if not srcs and any(number in [int(n) for n in TRACKING.findall(d.read_text())]
                            for d in (root / "docs" / "roadmap").glob(f"phase-{phase}-*.md")):
            continue
        if not srcs:
            problems.append(f"MIGRATED.jsonl maps phase {phase} to #{number}, and the plan "
                            f"names no doc for it")
        for s in srcs:
            docs[s] = number
    return docs, problems


def run(plan: list[dict], apply: bool, root: Path = ROOT, git_mv=None) -> int:
    issues, phases = read_migrated(root / "docs" / "issues" / "MIGRATED.jsonl")
    docs, problems = plan_docs(plan, phases, root)
    moves = []
    for r in plan:
        if r.get("kind") != "issue":
            continue
        old = f"{int(r['old_id']):04d}"
        if old not in issues:
            continue
        src = root / r["source"] if r.get("source") else None
        if src is None or not src.is_file():
            dst = root / "docs" / "issues" / "archived" / Path(r.get("source") or "").name
            if not dst.is_file():
                problems.append(f"issue {old}: neither {r.get('source')} nor its archived copy exists")
            continue
        moves.append((src, issues[old]))
    # Every other migrated file still live: one FOLDED into a work item (its
    # MIGRATED.jsonl line has both `old` and `item`), whose record the plan
    # holds as a work item, or not at all once its phase doc is mapped. On
    # 2026-12-10 seven such files (2428, 2543, 2633, 2658, 2693, 2845, 2852)
    # stayed open in docs/issues/ after their issues existed. MIGRATED.jsonl
    # is the record, so it decides, not the plan.
    planned = {src for src, _ in moves}
    for old, number in sorted(issues.items()):
        for src in sorted((root / "docs" / "issues").glob(f"{old}-*.md")):
            if src not in planned:
                moves.append((src, number))
    rewrites = []
    for rel, number in sorted(docs.items()):
        p = root / rel
        if not p.is_file():
            problems.append(f"{rel}: the plan's doc for #{number} does not exist")
            continue
        text = p.read_text(encoding="utf-8")
        new, how = add_tracking(text, number)
        if how not in ("added", "present"):
            problems.append(f"{rel}: {how}")
            continue
        new, n = strip_item_status(new)
        if new != text:
            rewrites.append((p, new, how, n))
    for prob in problems:
        print(f"migrate-docs: PROBLEM: {prob}", file=sys.stderr)
    print(f"migrate-docs: {len(moves)} issue file(s) to archive, {len(rewrites)} phase doc(s) "
          f"to rewrite ({sum(r[3] for r in rewrites)} item status line(s) removed)")
    for src, n in moves:
        print(f"  archive {src.relative_to(root)} -> #{n}")
    for p, _, how, n in rewrites:
        print(f"  {p.relative_to(root)}: Tracking {how}, {n} status line(s) removed")
    if problems:
        print("migrate-docs: STOP, nothing written.", file=sys.stderr)
        return 1
    if not apply:
        print("migrate-docs: DRY RUN, nothing written. --apply moves and rewrites.")
        return 0
    mv = git_mv or (lambda a, b: subprocess.run(["git", "-C", str(root), "mv", str(a), str(b)],
                                                check=True))
    moved = {str((src.parent / src.name).relative_to(root)):
             str((src.parent / "archived" / src.name).relative_to(root)) for src, _ in moves}
    for src, n in moves:
        dst = src.parent / "archived" / src.name
        text = migrate_issue_file(src.read_text(encoding="utf-8"), n)
        text = relink(text, str(src.parent.relative_to(root)), str(dst.parent.relative_to(root)), moved)
        src.write_text(text, encoding="utf-8")
        mv(src, dst)
    for p, new, _, _ in rewrites:
        p.write_text(new, encoding="utf-8")
    print("migrate-docs: done; review with `git diff --stat`, then `git add` the paths")
    return 0


# fixture dirs, spelled apart so check-doc-refs does not read a fixture name
# as a reference to a real document
_ISS, _MAP = "docs/" + "issues", "docs/" + "roadmap"
# a fixture issue number, held in a name so check-prose-issue-refs does not
# read the fixture's URL as a citation of a real issue
FAKE_ISSUE = 5301


def self_test() -> int:
    doc = ("# Phase 901 — x\n\n**Status (2026-12-05).** OPEN.\n\n## Work items\n\n"
           "### W1 — a\n\n- **Status:** DONE (#1)\n- **Owner:** nros 118\n\n"
           "### W1a — b\n\n- **Status:** OPEN\n\ntext\n\n"
           "### H2 — c\n\n- **Status:** BLOCKED (x)\n\n## Order\n\n- **Status:** kept\n")
    issue = "---\nid: 0901\ntitle: t\nstatus: open\n---\n\nbody\n"
    checks = []
    moved_doc = ("[a](../roadmap/phase-1-x.md#w2) [b](archived/y.md) [c](z.md) "
                 "[d](https://x.org/a.md) [e](#top) [f](../patches/p.patch \"t\")")
    relinked = relink(moved_doc, "docs/issues", "docs/issues/archived",
                      {"docs/issues/z.md": "docs/issues/archived/z.md"})
    checks += [
        ("a moved file's relative links still name what they named",
         relinked == "[a](../../roadmap/phase-1-x.md#w2) [b](y.md) [c](z.md) "
                     "[d](https://x.org/a.md) [e](#top) [f](../../patches/p.patch \"t\")"),
    ]
    new, how = add_tracking(doc, 7)
    new2, n = strip_item_status(new)
    checks += [
        ("the Tracking line goes on the line after the title",
         how == "added" and new.startswith("# Phase 901 — x\n\n**Tracking:** #7\n")),
        ("each work item loses its Status line and nothing else",
         n == 3 and "- **Owner:** nros 118" in new2 and "OPEN.\n" in new2
         and "- **Status:** kept" in new2),
        ("a present Tracking line is left alone", add_tracking(new, 7)[1] == "present"),
        ("a Tracking line naming another issue is refused",
         "not #8" in add_tracking(new, 8)[1]),
        ("an issue file becomes migrated with its link",
         migrate_issue_file(issue, FAKE_ISSUE).startswith(
             "---\nid: 0901\ntitle: t\nstatus: migrated\nmigrated_to: "
             f"{REPO_URL}/issues/{FAKE_ISSUE}\n---\n")),
    ]
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        (root / "docs/issues/archived").mkdir(parents=True)
        (root / "docs/roadmap").mkdir(parents=True)
        (root / f"{_ISS}/0901-x.md").write_text(issue)
        (root / f"{_ISS}/0902-y.md").write_text(issue.replace("0901", "0902"))
        # Folded into a work item: MIGRATED has `old` AND `item`, and the plan
        # does not name the file (its phase doc may be mapped already).
        (root / f"{_ISS}/0903-z.md").write_text(issue.replace("0901", "0903"))
        (root / f"{_MAP}/phase-901-x.md").write_text(doc)
        (root / "docs/issues/MIGRATED.jsonl").write_text(
            '{"old": "0901", "number": 5301, "title": "t"}\n'
            '{"phase": 901, "number": 5302, "title": "T"}\n'
            '{"phase": 901, "item": "W1", "number": 5303, "title": "w"}\n'
            '{"phase": 901, "item": "W1a", "old": "0903", "number": 5304, "title": "z"}\n')
        plan = [{"kind": "issue", "old_id": 901, "source": f"{_ISS}/0901-x.md"},
                {"kind": "issue", "old_id": 902, "source": f"{_ISS}/0902-y.md"},
                {"kind": "tracking", "phase": 901, "source": f"{_MAP}/phase-901-x.md"}]
        mv = lambda a, b: os.replace(a, b)  # noqa: E731
        quiet = open(os.devnull, "w")
        old = sys.stdout, sys.stderr
        sys.stdout = sys.stderr = quiet
        try:
            rc_nodoc = run(plan[:2], False, root, mv)
            rc_dry = run(plan, False, root, mv)
            dry_untouched = (root / f"{_ISS}/0901-x.md").is_file()
            rc1 = run(plan, True, root, mv)
            after1 = (root / f"{_MAP}/phase-901-x.md").read_text()
            rc2 = run(plan, True, root, mv)
            after2 = (root / f"{_MAP}/phase-901-x.md").read_text()
            # Mapped now (the doc carries its Tracking line): a later plan
            # omits it, as migrate-plan skips a mapped doc, and that is fine.
            rc_mapped = run(plan[:2], False, root, mv)
        finally:
            sys.stdout, sys.stderr = old
            quiet.close()
        arch = root / f"{_ISS}/archived/0901-x.md"
        checks += [
            ("a dry run moves and rewrites nothing", rc_dry == 0 and dry_untouched),
            ("--apply archives the migrated file only, as migrated",
             rc1 == 0 and arch.is_file() and "status: migrated" in arch.read_text()
             and (root / f"{_ISS}/0902-y.md").is_file()),
            ("--apply rewrites the phase doc from the tracking line, not the work item's",
             "**Tracking:** #5302" in after1 and "- **Status:** DONE" not in after1),
            ("a second --apply changes nothing", rc2 == 0 and after2 == after1),
            ("a file folded into a work item is archived too, from MIGRATED.jsonl alone",
             (root / f"{_ISS}/archived/0903-z.md").is_file()
             and "issues/5304" in (root / f"{_ISS}/archived/0903-z.md").read_text()
             and not (root / f"{_ISS}/0903-z.md").exists()),
            ("a tracking line the plan has no doc for is refused", rc_nodoc == 1),
            ("a phase whose doc is mapped already is not a problem when the plan omits it",
             rc_mapped == 0),
        ]
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'} {n}")
    if bad:
        print(f"migrate-docs self-test: FAILED ({len(bad)})")
        return 1
    print(f"migrate-docs self-test: OK ({len(checks)} checks)")
    return 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    if self_test() != 0:
        return 1
    if not argv or argv[0].startswith("-"):
        print(__doc__, file=sys.stderr)
        return 2
    plan = [json.loads(x) for x in Path(argv[0]).read_text(encoding="utf-8").splitlines()
            if x.startswith("{")]
    return run(plan, "--apply" in argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
