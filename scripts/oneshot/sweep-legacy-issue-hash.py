#!/usr/bin/env python3
"""Rewrite legacy `issue #N` references to the old-id spelling `issue 0NNN`.

phase-596 W11f. Issues are moving to GitHub, where `issue #N` names GitHub
issue N. Before the move, the tree already held ~860 references spelled
`issue #N` / `issue-#N` / `issues #N/#M` that mean the OLD docs/issues id N.
Old ids and GitHub numbers overlap, so those must be respelled before the
first GitHub reference is written, or `issue 0141` silently changes meaning.

A reference is rewritten only when `docs/issues[/archived]/0NNN-*.md` exists,
so every rewrite is checkable by a file. Everything else is LISTED, not
guessed:

  * no such file (the number may be a real GitHub issue or PR);
  * inside a double-quoted string on a code line (text a program prints, a
    test may grep);
  * in a file this sweep must not edit (published release notes, changelog
    history, CLAUDE.md, files another session owns).

Dry run by default; `--apply` writes. Rerunnable: a rewritten reference no
longer matches.

  sweep-legacy-issue-hash.py [--apply] [--report FILE]
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

# `issue 0141`, `issue-0141`, `issues 0133`. The `#` is what makes it legacy;
# `issue 0141` is already the old-id spelling, and a LEADING ZERO (`issue
# #0288`) is unambiguous as it stands (GitHub never writes one), so both are
# left alone.
HEAD = re.compile(r"\b(?P<word>[Ii]ssues?|ISSUES?)(?P<sep>[ -]|\s+)#(?P<num>[1-9]\d{0,3})\b(?!-\d)")
# Further ids in a list after the first: `issues 0133/0134`, `#0883, #0884`,
# `#1 and #2`. Only a `#`-prefixed number continues the list.
TAIL = re.compile(r"(?P<sep>\s*(?:/|-|,|,?\s+and|,?\s+or)\s*)#(?P<num>[1-9]\d{0,3})\b(?!-\d)")

CODE_EXTS = (".rs", ".c", ".h", ".hpp", ".cpp", ".cc", ".py", ".sh", ".bash", ".cmake",
             ".just", ".toml", ".yml", ".yaml", ".js", ".ts", ".fish", ".conf", ".ld")
CODE_NAMES = ("justfile", "CMakeLists.txt", "Makefile", "Kconfig")

# Not edited here; listed for their owners.
HANDS_OFF = (
    ("third-party/", "vendored"),
    ("docs/issues/archived/", "archived history (exempt from the prose gates)"),
    ("book/src/migrating/releases/", "published release notes"),
    ("CHANGELOG", "changelog history"),
    ("changelog.d/", "changelog fragments"),
    ("CLAUDE.md", "agents do not edit CLAUDE.md: the user applies a diff"),
    ("AGENTS.md", "owned by the issue-migration docs work (W11h)"),
    ("docs/issues/README.md", "owned by the issue-migration docs work (W11h)"),
)


# The island-shaped Zephyr snapshot's inputs: an edit to any of them, a
# comment included, needs a live snapshot check (`check-island-snapshot-
# inputs`), so they are respelled separately, with that check, not here.
ISLAND_INPUTS = "tests/fixtures/knob-delivery/island-shaped-zephyr/inputs.txt"


def island_inputs() -> set[str]:
    try:
        with open(os.path.join(ROOT, ISLAND_INPUTS), encoding="utf-8") as fh:
            return {ln.strip() for ln in fh if ln.strip() and not ln.startswith("#")}
    except OSError:
        return set()


def old_ids() -> set[int]:
    ids = set()
    for rel in ("docs/issues", "docs/issues/archived"):
        d = os.path.join(ROOT, rel)
        for name in os.listdir(d) if os.path.isdir(d) else ():
            m = re.match(r"(\d{4})-.*\.md$", name)
            if m:
                ids.add(int(m.group(1)))
    return ids


def tracked_files() -> list[str]:
    out = subprocess.run(["git", "-C", ROOT, "ls-files", "-z"], capture_output=True,
                         text=True, check=True).stdout
    return [p for p in out.split("\0") if p]


def hands_off(path: str, island: set[str] = frozenset()) -> str | None:
    if path in island:
        return "an island-snapshot input: respell with a live snapshot check"
    for prefix, why in HANDS_OFF:
        if path.startswith(prefix) or os.path.basename(path).startswith(prefix):
            return why
    return None


def is_code(path: str) -> bool:
    return path.endswith(CODE_EXTS) or os.path.basename(path) in CODE_NAMES


def in_string(line: str, pos: int) -> bool:
    """A double-quoted string is open at `pos` (an odd count of unescaped `"`)."""
    return len(re.findall(r'(?<!\\)"', line[:pos])) % 2 == 1


def sweep_line(line: str, have: set[int], code: bool):
    """(new text, [(line number, num, rewritten?, why)]) over a whole file's
    text, so a reference split across a line break (`issues` then `#146` on
    the next line) is one reference."""
    notes = []
    out, pos = [], 0
    for m in HEAD.finditer(line):
        if m.start() < pos:
            continue
        ids = [(m.group("sep"), m.group("num"), m.start("num") - 1, m.end("num"))]
        end = m.end()
        while True:
            t = TAIL.match(line, end)
            if not t:
                break
            ids.append((t.group("sep"), t.group("num"), t.start("num") - 1, t.end("num")))
            end = t.end()
        out.append(line[pos:m.start()])
        out.append(m.group("word"))
        bol = line.rfind("\n", 0, m.start()) + 1
        quoted = code and in_string(line[bol:], m.start() - bol)
        lineno = line.count("\n", 0, m.start()) + 1
        first = True
        out_pos = m.start("num") - 1
        for _sep, num, hpos, npos in ids:
            n = int(num)
            if first:
                out.append(m.group("sep"))
            else:
                out.append(line[out_pos:hpos])
            if quoted:
                notes.append((lineno, num, False, "inside a quoted string on a code line"))
                out.append(line[hpos:npos])
            elif n in have:
                notes.append((lineno, num, True, f"{n:04d}"))
                out.append(f"{n:04d}")
            else:
                notes.append((lineno, num, False, f"no docs/issues file {n:04d}"))
                out.append(line[hpos:npos])
            out_pos = npos
            first = False
        pos = end
    out.append(line[pos:])
    return "".join(out), notes


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--apply", action="store_true")
    ap.add_argument("--report", default=None)
    a = ap.parse_args(argv)

    have = old_ids()
    island = island_inputs()
    rewritten = files_changed = 0
    listed: list[str] = []
    for path in tracked_files():
        full = os.path.join(ROOT, path)
        if os.path.islink(full) or not os.path.isfile(full):
            continue
        try:
            text = open(full, encoding="utf-8").read()
        except (UnicodeDecodeError, OSError):
            continue
        if not HEAD.search(text):
            continue
        why_off = hands_off(path, island)
        code = is_code(path)
        new, notes = sweep_line(text, have, code)
        for n, num, done, why in notes:
            if done and not why_off:
                rewritten += 1
            else:
                listed.append(f"{path}:{n}: #{num}: {why_off or why}")
        if not why_off and new != text:
            files_changed += 1
            if a.apply:
                with open(full, "w", encoding="utf-8") as fh:
                    fh.write(new)

    verb = "rewrote" if a.apply else "would rewrite"
    print(f"sweep-legacy-issue-hash: {verb} {rewritten} reference(s) in {files_changed} "
          f"file(s); {len(listed)} listed for hand review")
    report = "\n".join(listed) + ("\n" if listed else "")
    if a.report:
        with open(a.report, "w", encoding="utf-8") as fh:
            fh.write(report)
    else:
        sys.stdout.write(report)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
