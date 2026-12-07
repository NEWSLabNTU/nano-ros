#!/usr/bin/env python3
"""A markdown LINK must resolve exactly. A prose mention may resolve loosely.

WHY THIS EXISTS (issue 1085). `check-doc-refs` already guards every
`docs/{design,issues}/NNNN-*.md` path written anywhere in the tree, and it
deliberately accepts a reference whose basename is at the named path OR in that
series' `archived/` directory. Its own header says why: archiving a resolved
issue MOVES it, and requiring every prose mention to be retargeted on archive
would be churn against a hundred documents that are still telling the truth.

That is the right rule for prose, and for a cmake error string. It is the wrong
rule for a MARKDOWN LINK, because a link is a thing a reader CLICKS. When
`docs/roadmap/phase-424-*.md` said

    | [#0835](../issues/0835-fixture-staleness-probe-families-restale-each-other.md) |

and the file had moved to `../issues/archived/…`, `check-doc-refs` was green and
the link was a 404 on GitHub. Swept 2026-09-05: **160 dead links across the live
docs**, of which 123 were exactly this — a live document pointing at where an
issue, phase or RFC used to be.

So the two gates split by what the reference IS, not by where it points:

  * `check-doc-refs`  — a PATH MENTIONED anywhere must name a document that
    exists somewhere in its series. Loose on purpose.
  * this gate         — a `[text](target)` LINK must resolve to the file or
    directory it actually names. Exact on purpose.

SCOPE, and why each exclusion is here rather than in a list of special cases:

  * `book/` and `book-internals/` have `check-book-links`, which knows about mdBook's `SUMMARY.md` and
    the generated `api/` trees this gate would flag wrongly.
  * `**/archived/**` is a HISTORICAL RECORD. A link in an archived document
    pointing at where a file was when that document was written is not a defect
    to fix; retargeting 434 of them would be a large diff no reader benefits
    from. They are counted instead, as a ratchet that may only fall.
  * Code spans are stripped before matching. `T operator[](i)` in prose is C++,
    not a link, and a gate that cannot tell the difference reports a defect in
    a sentence about operator overloading.

Exit 0 when every live markdown link resolves, 1 otherwise.
"""

import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
import issue_status  # noqa: E402

# A tracked-but-absent target that is CORRECT for a reader. Each entry needs a
# reason, because an exemption list is how a gate stops being one.
EXEMPT = {
    # Generated and gitignored ON PURPOSE (issues 0883/0884): a committed open
    # list was the per-PR conflict site that serialised the merge queue, and
    # GitHub's server-side rebase runs no `.gitattributes` merge driver, so
    # untracking it was the only fix that reached the queue. It exists on any
    # tree that has run `python3 scripts/gen-issue-index.py`, which is what the
    # sentence linking it tells the reader to do.
    "docs/issues/open.md",
}

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
# A reference-style DEFINITION, `[label]: target`. Issue 1545: the first
# version read inline links only, so RFC-0034's `[issue 0006]: ../issues/0006-…`
# kept pointing at where the issue was before it was archived, and every
# `[issue 0006]` use of that label 404'd on a green gate — issue 1085's shape
# one spelling over. The definition is where the target lives, so it is the
# one line to check. Up to three spaces of indent, per CommonMark; `<t>` form
# unwrapped.
REFDEF = re.compile(r"^ {0,3}\[(?!\^)[^\]\n]+\]:[ \t]*<?([^\s>]+)>?", re.M)


def strip_blocks(text):
    """Remove code BLOCKS from the text, keeping line numbers intact.

    Three forms, and the third was found the hard way: this gate's OWN issue
    file quotes the broken link it is about, as a 4-space indented block —

            | [#0835](../issues/0835-….md) | fixtures | … |

    — and the first version of this function stripped fences and inline spans
    only, so it reported the illustration as a defect. A gate that cannot read
    its own documentation is not one anybody keeps.

    Inline spans are left in place here: the path pass reads them.
    """
    # Fenced, ``` or ~~~.
    text = re.sub(r"^(```|~~~).*?^\1", lambda m: "\n" * m.group(0).count("\n"),
                  text, flags=re.S | re.M)
    # Indented: four spaces or a tab, but only where a block can START — after a
    # blank line — so an ordinary wrapped list item is not swallowed.
    out, prev_blank = [], True
    for line in text.split("\n"):
        if prev_blank and (line.startswith("    ") or line.startswith("\t")) and line.strip():
            out.append("")
        else:
            out.append(line)
            prev_blank = not line.strip()
    return "\n".join(out)


def strip_code(text):
    """Remove every form of code: blocks, then inline spans."""
    return re.sub(r"`[^`\n]*`", "", strip_blocks(text))


def tracked_paths(root):
    r = subprocess.run(["git", "-C", root, "ls-files"], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"check-markdown-links: `git ls-files` failed in {root}")
    return set(r.stdout.split())


def dead_links(root, files, tracked, dirs):
    out = []
    for f in files:
        try:
            with open(os.path.join(root, f), encoding="utf8") as fh:
                text = strip_code(fh.read())
        except OSError:
            continue
        for m in [*LINK.finditer(text), *REFDEF.finditer(text)]:
            target = m.group(1).split("#")[0]
            if not target or target.startswith(("http://", "https://", "mailto:", "<")):
                continue
            p = os.path.normpath(os.path.join(os.path.dirname(f), target))
            if p in tracked or p in dirs or p in EXEMPT:
                continue
            # phase-596 W11f: an old issue file whose id MIGRATED.jsonl maps
            # IS that GitHub issue; the link resolves through the migration
            # record until the sweep that rewrites old ids reaches it.
            if issue_status.migrated_path(p, root) is not None:
                continue
            line = text[:m.start()].count("\n") + 1
            out.append((f, line, target, p))
    return out


# A repo path written in backticks (issue 3144). The link pass above strips
# code spans, so `docs/roadmap/phase-329-….md` in prose was invisible to it
# while the file moved to `archived/` (issue 3142's AGENTS.md line). That is
# issue 0196's shape: the gate's reach was narrower than GL-0048's rule.
#
# A span counts as a repo path only when it is ONE token, contains a `/`, and
# its first segment is a tracked top-level directory. That is what keeps
# `cmd/locate.rs` (crate-relative shorthand) and `T operator[](i)` out. A
# trailing `:LINE` or `:A-B` is a location, not part of the path.
SPAN = re.compile(r"(?<!`)`([^`\n]+)`(?!`)")
LINE_SUFFIX = re.compile(r":\d+(-\d+)?$")
# A template or a pattern names no one file: `NNNN-slug.md`, `<ws>/build/…`,
# `examples/*/rust`, `${VAR}/x`, `phase-…`.
PLACEHOLDER = re.compile(r"[<>*{}$\[\]…]|\.\.\.|NNN|XXX")


def backticked_paths(text, top):
    """Yield (offset, token) for each span that looks like a repo path."""
    for m in SPAN.finditer(text):
        tok = m.group(1).strip().rstrip(".,;:")
        if not tok or any(c.isspace() for c in tok):
            continue
        tok = LINE_SUFFIX.sub("", tok.split("#")[0])
        if "/" not in tok or tok.startswith(("/", "./", "../", "~")):
            continue
        if "://" in tok or PLACEHOLDER.search(tok):
            continue
        if tok.split("/")[0] not in top:
            continue
        yield m.start(), tok


def git_ignored(root, paths):
    """The subset of `paths` the tree ignores: build output, `open.md`."""
    if not paths:
        return set()
    r = subprocess.run(["git", "-C", root, "check-ignore", "--stdin"],
                       input="\n".join(sorted(paths)) + "\n",
                       capture_output=True, text=True)
    return set(r.stdout.split())


def dead_paths(root, files, tracked, dirs, ignored=git_ignored):
    """Backticked repo paths that name nothing in the tree.

    A path resolves from the repo root, or from the document's own directory or
    any directory above it, because a package README writes `tests/x.rs` for
    its own `tests/`. Exact otherwise: unlike `check-doc-refs`, the `archived/`
    sibling does not count, since the reader is told a path and finds nothing
    there (issue 3142's phase-329 line passed that gate for that reason).
    """
    top = {p.split("/")[0] for p in tracked if "/" in p}
    cands = []
    for f in files:
        try:
            with open(os.path.join(root, f), encoding="utf8") as fh:
                text = strip_blocks(fh.read())
        except OSError:
            continue
        for off, tok in backticked_paths(text, top):
            t = tok.rstrip("/")
            bases, d = [""], os.path.dirname(f)
            while d:
                bases.append(d)
                d = os.path.dirname(d)
            if any(os.path.normpath(os.path.join(b, t)) in tracked
                   or os.path.normpath(os.path.join(b, t)) in dirs for b in bases):
                continue
            if issue_status.migrated_path(t, root) is not None:
                continue  # a migrated issue's old path (phase-596 W11f)
            cands.append((f, text[:off].count("\n") + 1, tok))
    # Ask with the trailing `/` too: a `sdk/` ignore rule matches a directory
    # only when the path says it is one.
    asked = {c[2].rstrip("/") for c in cands}
    skip = {p.rstrip("/") for p in ignored(root, asked | {a + "/" for a in asked})}
    return [c for c in cands if c[2].rstrip("/") not in skip | EXEMPT]


DATED_NAME = re.compile(r"(^|[^0-9])\d{4}-\d{2}-\d{2}([^0-9]|$)")


def is_dated_record(path):
    """A document that records the tree as it was, decided by its SHAPE.

    The path pass holds a document to the tree as it is now, which is right
    for a living RFC or an active phase doc: those claim to be current, so a
    dead path there is a defect. A record says what was true when it was
    written, and a file it names may since have been deleted with nothing in
    its place. Three shapes, none of them a list of directories:

      * an `archived/` segment: archived phases, issues and RFCs;
      * a date in the file name: `audit-findings-2026-07-28.md`, a dated plan;
      * the changelog series: `CHANGELOG.md` and `changelog.d/` fragments.
    """
    parts = path.split("/")
    if "archived" in parts[:-1]:
        return True
    if DATED_NAME.search(parts[-1]):
        return True
    return parts[-1] == "CHANGELOG.md" or "changelog.d" in parts[:-1]


def all_dirs(tracked):
    """Every directory that holds a tracked file, at any depth."""
    dirs = set()
    for p in tracked:
        d = os.path.dirname(p)
        while d and d not in dirs:
            dirs.add(d)
            d = os.path.dirname(d)
    return dirs


def path_baseline_path(root):
    return os.path.join(root, ".config", "backticked-path-baseline.txt")


def read_path_baseline(root):
    """`<count> <file>` rows; a file not listed is held to zero."""
    out = {}
    try:
        with open(path_baseline_path(root), encoding="utf8") as fh:
            for line in fh:
                line = line.split("#")[0].strip()
                if line:
                    n, f = line.split(None, 1)
                    out[f] = int(n)
    except OSError:
        return None
    return out


def per_file(dead):
    counts = {}
    for f, _line, _tok in dead:
        counts[f] = counts.get(f, 0) + 1
    return counts


def path_ratchet(counts, baseline):
    """Files whose count rose above the baseline: (file, now, allowed)."""
    return [(f, n, baseline.get(f, 0)) for f, n in sorted(counts.items())
            if n > baseline.get(f, 0)]


def partition(tracked):
    live, archived = [], []
    for f in sorted(tracked):
        if not f.endswith(".md") or f.startswith(("book/", "book-internals/")):
            continue
        (archived if "/archived/" in f else live).append(f)
    return live, archived


def baseline_path(root):
    return os.path.join(root, ".config", "archived-doc-dead-links.txt")


def read_baseline(root):
    try:
        with open(baseline_path(root), encoding="utf8") as fh:
            for line in fh:
                line = line.split("#")[0].strip()
                if line:
                    return int(line)
    except (OSError, ValueError):
        pass
    return None


def self_test(quiet=False):
    """Negative control: the rule must FIRE on the shape it exists for.

    Runs on the NORMAL path — `check-gate-selftests` holds this file to that,
    and a control nobody runs decays into a comment.
    """
    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        os.makedirs(os.path.join(tmp, "docs", "issues", "archived"))
        os.makedirs(os.path.join(tmp, "docs", "roadmap"))
        moved = "docs/issues/archived/0835-a.md"
        open(os.path.join(tmp, moved), "w").write("x\n")
        page = "docs/roadmap/phase-1-b.md"

        def check(body, tracked_extra=()):
            with open(os.path.join(tmp, page), "w", encoding="utf8") as fh:
                fh.write(body)
            tracked = {moved, page} | set(tracked_extra)
            dirs = {os.path.dirname(p) for p in tracked}
            return dead_links(tmp, [page], tracked, dirs)

        # The exact 1085 shape: the file moved to archived/ and the link did not.
        got = check("see [#0835](../issues/0835-a.md)\n")
        assert len(got) == 1, f"the moved-to-archived link must fire; got {got}"

        # Retargeted — silent.
        got = check("see [#0835](../issues/archived/0835-a.md)\n")
        assert got == [], f"a resolving link must not fire; got {got}"

        # C++ in prose is not a link. This one matters: `T operator[](i)` is in
        # a live design doc and a gate that flags it is a gate people turn off.
        got = check("`T operator[](i)` does the same\n")
        assert got == [], f"an inline code span must not be parsed as a link; got {got}"

        # …and the same text inside a fence.
        got = check("```\nT operator[](i)\n```\n")
        assert got == [], f"a fenced block must not be parsed as a link; got {got}"

        # An INDENTED block is code too. This case is not hypothetical: issue
        # 1085's own file quotes the dead link it is about as an indented block,
        # and the first version of this gate flagged its own documentation.
        got = check("prose\n\n    [#0835](../issues/0835-a.md)\n\nmore prose\n")
        assert got == [], f"an indented code block must not be parsed as a link; got {got}"

        # But an indented line that is NOT after a blank line is a wrapped list
        # item, not a code block, and its link still counts.
        got = check("- a list item\n    [#0835](../issues/0835-a.md)\n")
        assert len(got) == 1, f"a wrapped list item is prose, not code; got {got}"

        # An external link is not this gate's business.
        got = check("[x](https://example.invalid/a.md)\n")
        assert got == [], f"an http link must not fire; got {got}"

        # A reference-style DEFINITION is a link too (issue 1545): the moved
        # target fires, the retargeted one does not.
        got = check("see [#0835].\n\n[#0835]: ../issues/0835-a.md\n")
        assert len(got) == 1, f"a dead reference definition must fire; got {got}"
        got = check("see [#0835].\n\n[#0835]: ../issues/archived/0835-a.md\n")
        assert got == [], f"a resolving reference definition must not fire; got {got}"
        got = check("[t]: <../issues/0835-a.md>\n")
        assert len(got) == 1, f"an angle-bracketed dead definition must fire; got {got}"

        # A link to a tracked DIRECTORY resolves.
        got = check("[dir](../issues/archived)\n")
        assert got == [], f"a directory link must not fire; got {got}"

        # phase-596 W11f: an issue MIGRATED.jsonl maps resolves through it, the
        # file moved or gone; an unmapped one still fires (the 1085 shape above).
        with open(os.path.join(tmp, "docs", "issues", "MIGRATED.jsonl"), "w") as fh:
            fh.write('{"old": "0836", "number": 5301, "title": "b"}\n')
        issue_status._MIGRATED.clear()
        try:
            got = check("see [#0836](../issues/0836-b.md)\n")
            assert got == [], f"a link to a migrated issue must resolve; got {got}"
            got = check("see [#0835](../issues/0835-a.md)\n")
            assert len(got) == 1, f"an unmigrated moved link must still fire; got {got}"
        finally:
            issue_status._MIGRATED.clear()

    # The backticked-path pass (issue 3144).
    with tempfile.TemporaryDirectory() as tmp:
        for d in ("docs/roadmap/archived", "packages/a/tests"):
            os.makedirs(os.path.join(tmp, d))
        moved = "docs/roadmap/archived/phase-1-a.md"
        own = "packages/a/tests/x.rs"
        page = "packages/a/README.md"
        for p in (moved, own):
            open(os.path.join(tmp, p), "w").write("x\n")

        def paths(body, ignored=()):
            with open(os.path.join(tmp, page), "w", encoding="utf8") as fh:
                fh.write(body)
            tracked = {moved, own, page}
            return dead_paths(tmp, [page], tracked, all_dirs(tracked),
                              ignored=lambda _r, ps: set(ps) & set(ignored))

        # Issue 3142's shape: the doc moved to archived/, the backticked path
        # did not. The archived sibling does NOT count.
        got = paths("see `docs/roadmap/phase-1-a.md`\n")
        assert len(got) == 1, f"a backticked path to a moved file must fire; got {got}"
        # …and a removed directory.
        got = paths("built in `packages/b/`\n")
        assert len(got) == 1, f"a backticked path to a missing dir must fire; got {got}"
        # Negative controls: each must stay silent.
        for body, why in [
            ("see `docs/roadmap/archived/phase-1-a.md:12`\n", "a resolving path with a line"),
            ("see `tests/x.rs`\n", "a path relative to the document's own package"),
            ("see `docs/issues/NNNN-slug.md`\n", "a placeholder template"),
            ("see `packages/*/README.md`\n", "a glob"),
            ("see `cmd/locate.rs`\n", "crate-relative shorthand, no top-level dir"),
            ("run `cargo build packages/b`\n", "a command, not one token"),
            ("```\nsee `packages/b/`\n```\n", "a fenced block"),
        ]:
            got = paths(body)
            assert got == [], f"{why} must not fire; got {got}"
        # phase-596 W11f: a backticked path to a migrated issue resolves.
        os.makedirs(os.path.join(tmp, "docs", "issues"))
        with open(os.path.join(tmp, "docs", "issues", "MIGRATED.jsonl"), "w") as fh:
            fh.write('{"old": "0836", "number": 5301, "title": "b"}\n')
        issue_status._MIGRATED.clear()
        try:
            got = paths("see `" + "/".join(("docs", "issues", "0836-b.md")) + "`\n")
            assert got == [], f"a backticked migrated issue path must resolve; got {got}"
            got = paths("see `" + "/".join(("docs", "issues", "0837-c.md")) + "`\n")
            assert len(got) == 1, f"an unmigrated backticked issue path must fire; got {got}"
        finally:
            issue_status._MIGRATED.clear()
        got = paths("see `packages/b/out/`\n", ignored={"packages/b/out/"})
        assert got == [], f"a gitignored path must not fire; got {got}"
        # The ratchet: rising above the baseline fails, at or below passes.
        assert path_ratchet({"f": 2}, {"f": 1}) == [("f", 2, 1)]
        assert path_ratchet({"f": 1}, {"f": 1}) == []
        assert path_ratchet({"g": 1}, {}) == [("g", 1, 0)]

    # Which documents the path pass holds to the current tree: one case per
    # dated-record shape, and the living documents that stay in.
    for path, dated in [
        ("docs/roadmap/archived/phase-1-a.md", True),
        ("docs/issues/archived/0001-a.md", True),
        ("docs/design/archived/embedded-integration.md", True),
        ("docs/development/audit-findings-2026-07-28.md", True),
        ("docs/development/audit-findings-2026-10-01-rerun.md", True),
        ("docs/superpowers/plans/2026-06-04-book-workspace-track.md", True),
        ("CHANGELOG.md", True),
        ("changelog.d/+550-w10-nuttx-configure.breaking.md", True),
        ("docs/design/0050-system-model.md", False),
        ("docs/roadmap/phase-530-nros-configure-single-pass.md", False),
        ("docs/research/zephyr-4.4-baseline.md", False),
        ("docs/reference/archived-doc-policy.md", False),
        ("docs/design/0104-dependency-pinning-and-project-lock.md", False),
    ]:
        assert is_dated_record(path) is dated, f"is_dated_record({path!r}) should be {dated}"

    if not quiet:
        print("check-markdown-links self-test: OK (41 case(s))")
    return 0


def main(argv):
    if "--self-test" in argv:
        return self_test()
    # Always, not only behind the flag. See `scripts/check-board-tiers.py`.
    rc = self_test(quiet=True)
    if rc:
        return rc

    tracked = tracked_paths(ROOT)
    dirs = {os.path.dirname(p) for p in tracked}
    live, archived = partition(tracked)

    bad = dead_links(ROOT, live, tracked, dirs)
    arch_bad = dead_links(ROOT, archived, tracked, dirs)
    # A dated record is not read for paths: it names the tree as it was
    # (`is_dated_record`). The link pass still reads it.
    path_dead = dead_paths(ROOT, [f for f in live if not is_dated_record(f)],
                           tracked, all_dirs(tracked))
    path_counts = per_file(path_dead)
    path_base = read_path_baseline(ROOT)

    if "--write-path-baseline" in argv:
        # Only shrinks: a file may fall or leave, never rise or join.
        if path_base is not None:
            rose = path_ratchet(path_counts, path_base)
            if rose:
                print("check-markdown-links: refusing to RAISE the path baseline:")
                for f, n, allowed in rose:
                    print(f"  {f}: {n} > {allowed}")
                print("  Fix the paths instead; the baseline only shrinks.")
                return 1
        with open(path_baseline_path(ROOT), "w", encoding="utf8") as fh:
            fh.write(
                "# Backticked repo paths in live documents that name nothing in the\n"
                "# tree, per file (scripts/check-markdown-links.py, issue 3144).\n"
                "# Dated records are not read (`is_dated_record`); what is left names a\n"
                "# file with no single successor, or one deleted on purpose.\n"
                "# A ratchet: a file's count may only fall, and a file not listed is\n"
                "# held to zero. Rewrite with --write-path-baseline, which refuses to\n"
                "# raise a count.\n"
            )
            for f, n in sorted(path_counts.items()):
                fh.write(f"{n} {f}\n")
        print(f"check-markdown-links: path baseline written "
              f"({sum(path_counts.values())} in {len(path_counts)} file(s))")
        return 0

    if "--write-baseline" in argv:
        os.makedirs(os.path.dirname(baseline_path(ROOT)), exist_ok=True)
        with open(baseline_path(ROOT), "w", encoding="utf8") as fh:
            fh.write(
                "# Dead markdown links inside `**/archived/**`, which this gate\n"
                "# counts rather than fixes: an archived document pointing at where\n"
                "# a file was WHEN IT WAS WRITTEN is a historical record, not a\n"
                "# defect. A ratchet, so the number may only fall.\n"
                f"{len(arch_bad)}\n"
            )
        print(f"check-markdown-links: baseline written ({len(arch_bad)})")
        return 0

    failed = False
    if bad:
        failed = True
        print(f"check-markdown-links: {len(bad)} dead link(s) in live documents:")
        for f, line, target, resolved in bad:
            print(f"  {f}:{line}")
            print(f"      [..]({target})  ->  {resolved}  (no such file or directory)")
        print(
            "\n  A markdown link is CLICKED, so it must resolve exactly.\n"
            "  `check-doc-refs` accepts the `archived/` sibling on purpose — that is\n"
            "  right for a prose mention and wrong for a link, which is how\n"
            "  `phase-424`'s #0835 row 404'd on a green gate (issue 1085).\n"
            "\n  Most of these are one edit: the document moved under `archived/`\n"
            "  when its issue was resolved. If the target is gone for good, drop the\n"
            "  link and keep the name as prose — a reader is better served by a name\n"
            "  than by a 404."
        )

    baseline = read_baseline(ROOT)
    if baseline is None:
        failed = True
        print("check-markdown-links: no archived-link baseline; run --write-baseline.")
    elif len(arch_bad) > baseline:
        failed = True
        print(
            f"\ncheck-markdown-links: archived documents now hold {len(arch_bad)} dead\n"
            f"  link(s), up from the baseline {baseline}. The ratchet only falls.\n"
            "  An archived document is a historical record, so its links are not\n"
            "  retargeted — but ADDING one means a live document was archived with\n"
            "  a link that was already dead, which is worth fixing before it moves."
        )

    if path_base is None:
        failed = True
        print("check-markdown-links: no path baseline; run --write-path-baseline.")
    else:
        rose = path_ratchet(path_counts, path_base)
        if rose:
            failed = True
            rose_files = {f for f, _n, _a in rose}
            print("\ncheck-markdown-links: backticked repo path(s) that name nothing in the tree:")
            for f, line, tok in path_dead:
                if f in rose_files:
                    print(f"  {f}:{line}: `{tok}`")
            for f, n, allowed in rose:
                print(f"  ({f}: {n} now, baseline {allowed})")
            print(
                "\n  A path in backticks is one a reader goes looking for (issue 3144).\n"
                "  If the file moved, write where it is now: `archived/` counts only\n"
                "  when the path says so. If it is gone, say so in prose. A template\n"
                "  takes `NNNN` or `<name>`; build output is skipped when gitignored."
            )

    if failed:
        return 1
    print(
        f"check-markdown-links: OK ({len(live)} live document(s), every link resolves; "
        f"{len(arch_bad)} dead in archived documents, baseline {baseline}; "
        f"{sum(path_counts.values())} backticked path(s) within the per-file baseline)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
