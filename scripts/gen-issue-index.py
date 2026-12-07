#!/usr/bin/env python3
"""Generate the OPEN-issues list in `docs/issues/open.md` — phase 395 W1.

(It lived in `docs/issues/README.md` until issue 0884 moved it out; the reason
is the paragraph below, and the authored README must not grow a second copy —
`check-issue-index` refuses one.)

The list is derivable: every issue file already carries `id`, `title`, `type`,
`area` and `status` in its frontmatter. Maintaining a second hand-written copy
buys nothing and costs a great deal, because that copy is a SHARED REGISTRY that
every agent touches.

Why this is a batching blocker and not a tidy-up
------------------------------------------------
A merge queue tests a batch only if the batch MERGES. `docs/issues/README.md` is
4,170 lines with 31 open rows scattered from line 68 to line 4,154, interleaved
with 291 "Recently resolved" entries — so two agents filing unrelated issues
collide in the same dense region and the batch cannot form at all. That is not a
prediction: this session hit it on a rebase, and separately found `main` carrying
**two open `#0824` rows** while `check-issue-index` reported OK (it compares
distinct ids to files, so a duplicate is invisible to it).

Why the generated rows are one line
-----------------------------------
The hand-written rows grew into paragraphs — a second copy of each issue's own
prose. An index of 31 open issues does not need 4,000 lines; the detail belongs
in the issue file, which already has it. So a row is `**#NNNN** (area, opened) —
title. See NNNN-*.` and nothing more.

Issues moving to GitHub (phase-596 W11e/W11f)
--------------------------------------------
`docs/issues/MIGRATED.jsonl` maps an old id to the GitHub issue it became.
`scripts/issues/migrate-docs.py --apply` then moves the file to `archived/`
with `status: migrated`, so it leaves this list by the same rule as a
resolved one (only live `status: open` files are listed). Between the
creation run and that move, a live file whose id is mapped keeps its row,
because its file still exists and `check-issue-index` holds rows to files,
and the row names the GitHub issue that is now the live record. The
mapping is read through `issue_status.migrated`, never here.

`Recently resolved` is NOT generated. It is genuinely hand-written history and
the convention says it is pruned per cycle, which is a judgement.

Usage
-----
    scripts/gen-issue-index.py           # rewrite the block
    scripts/gen-issue-index.py --check   # fail if it would change
"""

import contextlib
import io
import argparse
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
from git_hook_env import nros_clear_inherited_git_env  # noqa: E402
from issue_purpose import PURPOSES, purposes  # noqa: E402
import issue_status  # noqa: E402 -- the ONE reader of MIGRATED.jsonl (phase-596 W11f)

# Before the first git call, at module scope so no entry path can skip it. The
# self-test below builds a throwaway repository, and an inherited `GIT_DIR`
# overrides both `cwd=` and `git -C` — measured DIRTY against a victim repo in
# both hook environment shapes before this line existed (issue 0986).
nros_clear_inherited_git_env()
INDEX = os.path.join(ROOT, "docs", "issues", "open.md")

# The authored preamble, used when the file does not exist yet. It is here
# rather than in the file because the file is generated end to end now: there is
# no committed copy to read a header out of.
HEADER = """# Open issues

Generated from the issue files — do not hand-edit, and do not commit. This file
is GITIGNORED: `scripts/gen-issue-index.py` writes it, `just check issue-index`
regenerates and verifies it, and nothing tracks it.

It used to be committed with `merge=union` (issue 0884), so two agents filing
issues concurrently would both land instead of colliding. That works locally and
NOT where it mattered: GitHub computes mergeability and rebases queue entries
SERVER-SIDE, where `.gitattributes` merge drivers do not run — measured
2026-09-03, a branch that rebased clean locally reported CONFLICTING on GitHub.
A generated file that every issue-touching PR edits was still a per-PR conflict
site, which is issue 0883's original complaint.

Untracked removes the class rather than mitigating it: there is nothing to
conflict on, and nothing to drift.

<!-- BEGIN GENERATED open-issue list — scripts/gen-issue-index.py -->
<!-- END GENERATED open-issue list -->
"""

BEGIN = "<!-- BEGIN GENERATED open-issue list — scripts/gen-issue-index.py -->"
END = "<!-- END GENERATED open-issue list -->"

FM = re.compile(r"^---\n(.*?)\n---", re.S)


def field(fm, name):
    """A frontmatter scalar, tolerating the folded multi-line form YAML allows."""
    m = re.search(rf"^{name}:\s*(.*?)(?=^\S+:|\Z)", fm, re.M | re.S)
    if not m:
        return ""
    val = " ".join(line.strip() for line in m.group(1).strip().split("\n"))
    return val.strip().strip('"').strip("'")


def open_issues(root=ROOT):
    # `--others --exclude-standard` as well as the cached set: a just-filed
    # issue is UNTRACKED until it is staged, and that is precisely the moment
    # this runs. Listing only tracked files made the generated index stale at
    # the one moment it is regenerated, so `check-issue-index` failed on the
    # new issue while the generator reported it had written the list.
    out = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard",
         ISSUE_PATHSPEC],
        cwd=root, capture_output=True, text=True, check=True,
    ).stdout.split()
    out = sorted(set(out))
    moved = issue_status.migrated(root)
    rows = []
    for rel in sorted(out):
        with open(os.path.join(root, rel), encoding="utf8") as fh:
            text = fh.read()
        m = FM.match(text)
        if not m:
            continue
        fm = m.group(1)
        if field(fm, "status") != "open":
            continue
        num = re.match(r"\d+", os.path.basename(rel)).group(0)
        rows.append(
            {
                "id": num,
                "title": field(fm, "title"),
                "area": field(fm, "area") or "—",
                "type": field(fm, "type"),
                "purposes": purposes(field(fm, "purpose")),
                "moved_to": moved.get(num),
            }
        )
    return rows


def render(rows):
    # issue 0884 — NO COUNT LINE, deliberately. A running total is one line that
    # EVERY issue-touching pull request rewrites at the same position, which is
    # the worst possible shape for concurrent edits: differing counts make git
    # keep both lines under `merge=union`, and matching counts merge silently to
    # a WRONG total (measured: two agents each taking 3 -> 4 produced "4" for
    # five issues). The number is derivable by counting the rows below it and
    # buys a reader nothing the list does not already show.
    lines = [
        BEGIN,
        "",
        "One line each — the detail lives in the issue file, which already has",
        "it. Regenerate with `scripts/gen-issue-index.py`; `check-issue-index`",
        "fails if this block drifts.",
        "",
    ]
    for r in rows:
        # A mapped id whose file has not moved yet: the GitHub issue is the
        # live record, so the row says where it went (phase-596 W11f).
        where = (f"Now issue #{r['moved_to']}." if r.get("moved_to")
                 else f"See `{r['id']}-*`.")
        lines.append(f"- **#{r['id']}** ({r['area']}) — {r['title']} {where}")
    # RFC-0116 D9 / phase-523 W3 — adoption-probe stops, grouped by the purpose
    # that hit them, so a round's count per purpose is read off this list. A stop
    # several probes hit lists each purpose and counts under each.
    if any(set(r["purposes"]) & set(PURPOSES) for r in rows):
        lines += ["", "Adoption-probe stops by purpose (`purpose:` frontmatter):", ""]
        for p in PURPOSES:
            ids = [f"#{r['id']}" for r in rows if p in r["purposes"]]
            lines.append(f"- {p}: {', '.join(ids) if ids else 'none open'}")
    lines += ["", END]
    return "\n".join(lines)


# The pathspec BOTH this generator and `scripts/check-issue-index.sh` enumerate
# with. It must stay in step with the copy there — `--self-test` asserts that.
#
# `[0-9]*`, NOT `0*`. The old spelling assumed every id begins with a zero, which
# is true only below 1000. At id 1000 the glob silently stops matching: the
# generator drops the issue from the list, the checker cannot see the file
# either, so the two agree about a set that is missing it and the gate passes
# GREEN. A ceiling that reports success is worse than one that errors — nothing
# would have pointed at this file.
ISSUE_PATHSPEC = "docs/issues/[0-9]*.md"


def self_test():
    """Prove the pathspec matches ids at and beyond the old 1000 ceiling.

    Runs `git ls-files` against a throwaway repo rather than asserting on a
    regex: what broke was GIT PATHSPEC matching, so testing anything else would
    pass while the real enumeration still dropped files.
    """
    import shutil, tempfile

    names = ["0001-a.md", "0999-b.md", "1000-c.md", "9999-d.md", "10000-e.md",
             "README.md", "open.md"]
    want = {"0001-a.md", "0999-b.md", "1000-c.md", "9999-d.md", "10000-e.md"}
    tmp = tempfile.mkdtemp()
    try:
        d = os.path.join(tmp, "docs", "issues")
        os.makedirs(d)
        for n in names:
            with open(os.path.join(d, n), "w", encoding="utf8") as fh:
                fh.write("---\nid: 1\nstatus: open\n---\n")
        subprocess.run(["git", "init", "-q"], cwd=tmp, check=True)
        out = subprocess.run(
            ["git", "ls-files", "--cached", "--others", "--exclude-standard",
             ISSUE_PATHSPEC],
            cwd=tmp, capture_output=True, text=True, check=True,
        ).stdout.split()
        got = {os.path.basename(x) for x in out}
        if got != want:
            print("gen-issue-index --self-test FAILED")
            print(f"  pathspec {ISSUE_PATHSPEC!r}")
            print(f"  missed:  {sorted(want - got)}")
            print(f"  extra:   {sorted(got - want)}")
            return 1

        # The id must be read from the WHOLE leading run of digits. A fixed
        # 4-char slice returns '1000' for '10000-e.md' — a different issue.
        for n in names:
            if n in want:
                m = re.match(r"\d+", n)
                assert m and n.startswith(m.group(0) + "-"), n
        if re.match(r"\d+", "10000-e.md").group(0) != "10000":
            print("gen-issue-index --self-test FAILED: id truncated")
            return 1

        # phase-596 W11f: both shapes. A mapped id whose file is still live
        # keeps its row and names its GitHub issue; a migrated file moved to
        # archived/ (`status: migrated`) is not listed at all.
        arch = os.path.join(d, "archived")
        os.makedirs(arch)
        with open(os.path.join(arch, "0998-gone.md"), "w", encoding="utf8") as fh:
            fh.write("---\nid: 998\nstatus: migrated\n---\n")
        with open(os.path.join(tmp, issue_status.MIGRATED), "w", encoding="utf8") as fh:
            fh.write('{"old": "0999", "number": 900, "title": "b"}\n'
                     '{"old": "0998", "number": 901, "title": "g"}\n'
                     '{"phase": 596, "number": 5211, "title": "t"}\n')
        issue_status._MIGRATED.pop(tmp, None)
        try:
            block = render(open_issues(tmp))
        finally:
            issue_status._MIGRATED.pop(tmp, None)
        row = [ln for ln in block.splitlines() if ln.startswith("- **#0999**")]
        if (len(row) != 1 or "Now issue #" + "900." not in row[0]
                or "- **#0001**" not in block or "See `0001-*`." not in block
                or "#0998" in block):
            print("gen-issue-index --self-test FAILED: a migrated issue is listed wrongly")
            print(block)
            return 1

        # The shell checker must enumerate the SAME set, or the two disagree
        # about which files exist and the gate compares mismatched sets.
        sh = os.path.join(ROOT, "scripts", "check-issue-index.sh")
        if os.path.exists(sh):
            with open(sh, encoding="utf8") as fh:
                sh_text = fh.read()
            if f"'{ISSUE_PATHSPEC}'" not in sh_text:
                print("gen-issue-index --self-test FAILED: "
                      f"check-issue-index.sh does not enumerate {ISSUE_PATHSPEC!r}")
                return 1
        print("gen-issue-index self-test: OK "
              "(pathspec matches ids >= 1000; checker agrees)")
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    if args.self_test:
        return self_test()
    # Always, not only behind the flag (phase-472 W9): a negative control
    # nobody runs decays into a comment. Quiet on success.
    with contextlib.redirect_stdout(io.StringIO()) as _selftest_out:
        _selftest_rc = self_test()
    if _selftest_rc:
        sys.stdout.write(_selftest_out.getvalue())
        return _selftest_rc

    rows = open_issues()
    block = render(rows)

    # The file is a BUILD ARTIFACT (gitignored) since the `merge=union`
    # mitigation was retired — see HEADER below and the module docstring. A
    # fresh clone therefore has no `open.md` at all, and regenerating one is the
    # normal path, not an error.
    try:
        with open(INDEX, encoding="utf8") as fh:
            text = fh.read()
    except FileNotFoundError:
        text = HEADER

    if BEGIN in text and END in text:
        start = text.index(BEGIN)
        stop = text.index(END) + len(END)
        new = text[:start] + block + text[stop:]
    else:
        if args.check:
            print(
                "gen-issue-index: no generated block in docs/issues/open.md.\n"
                "Run scripts/gen-issue-index.py to create it."
            )
            return 1
        print("gen-issue-index: no block found; printing it for placement:\n")
        print(block)
        return 0

    if args.check:
        if new != text:
            print(
                "gen-issue-index: the open-issue list is STALE.\n"
                "  Run: python3 scripts/gen-issue-index.py"
            )
            return 1
        print(f"gen-issue-index OK — {len(rows)} open issue(s), list matches the files.")
        return 0

    with open(INDEX, "w", encoding="utf8") as fh:
        fh.write(new)
    print(f"wrote {INDEX} — {len(rows)} open issue(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
