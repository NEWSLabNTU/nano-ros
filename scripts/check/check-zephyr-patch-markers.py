#!/usr/bin/env python3
"""Issue 3090 (user ruling 2026-12-02, D2) -- Zephyr patch sets stay ADDITIVE
across the releases that share one store workspace.

The store keeps one west workspace per Zephyr line, and every nano-ros release
on a host builds against it. `nros build` applies the running release's patch
set to that workspace when it records another (orchestration/zephyr_patchset.rs),
so a newer release's set also lands under an older pinned release. That is safe
only while no later set removes a hunk an earlier release checks for.

A release finds its hunks by MARKER LINE (`# nano-ros: board facts`, ...): the
configure refuses a workspace whose zephyr-lang-rust lacks one
(`nros_check_zephyr_rust_cargo_patch` in cmake/NanoRosBoardFacts.cmake). So
the contract is held over the marker lines, through an append-only ledger,
`config/zephyr-patch-markers.txt`:

  1. every marker a shipped check requires is on the ledger;
  2. every ledger marker is still WRITTEN by some script under scripts/zephyr/;
  3. the ledger only grows: against the merge base with origin/main, no row is
     removed. Without that history (a shallow clone) this half is reported
     NOT VERIFIED rather than passed.

What this does not see: a hunk rewritten under an unchanged marker. A release
reads the marker, not the hunk's body, so the marker is the contract; a hunk
whose meaning changes is a new marker.

  check-zephyr-patch-markers.py [--self-test]
"""
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from lib.git_history import HistoryUnknown, history_git, history_objects_unreadable  # noqa: E402
LEDGER = "config/zephyr-patch-markers.txt"
CHECKERS = ["cmake/NanoRosBoardFacts.cmake"]
REQUIRED = re.compile(r'"(# nano-ros: [^|"]+)\|')


def ledger_rows(text):
    return [
        line.strip()
        for line in text.splitlines()
        if line.strip() and not line.lstrip().startswith("##")
    ]


def required_markers(root):
    out = set()
    for rel in CHECKERS:
        p = root / rel
        if p.is_file():
            out.update(m.strip() for m in REQUIRED.findall(p.read_text()))
    return out


def written_text(root):
    """Every file under scripts/zephyr/: the tracked ones (an index lookup)."""
    try:
        listed = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z", "scripts/zephyr"],
            capture_output=True, check=True,
        ).stdout.decode().split("\0")
    except (subprocess.CalledProcessError, FileNotFoundError):
        # Not a repository: only the self-test's temp tree, a dozen files.
        base = root / "scripts" / "zephyr"
        listed = [
            str(p.relative_to(root))
            for p in base.rglob("*")  # walk-ok: the self-test's temp tree is no repository
            if p.is_file()
        ]
    parts = []
    for rel in sorted(f for f in listed if f):
        p = root / rel
        if p.is_file():
            parts.append(p.read_text(errors="replace"))
    return "\n".join(parts)


def base_ledger(root):
    """The ledger at the merge base with origin/main, or None when unknown."""
    try:
        base = subprocess.run(
            ["git", "-C", str(root), "merge-base", "HEAD", "origin/main"],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
    except (subprocess.CalledProcessError, FileNotFoundError):
        return None
    if history_objects_unreadable(root):
        return None
    try:
        # One path at one commit: a handful of objects, so a lazy fetch is fine.
        listed = history_git(root, "ls-tree", "--name-only", base, "--", LEDGER, fetch=True)
        # A ledger the base does not have yet is an empty one: everything on
        # it is new, so nothing can have been removed.
        if not listed.stdout.strip():
            return []
        shown = history_git(root, "cat-file", "blob", f"{base}:{LEDGER}", fetch=True)
    except HistoryUnknown:
        return None
    return ledger_rows(shown.stdout)


def check(root, base_rows):
    problems = []
    ledger_path = root / LEDGER
    if not ledger_path.is_file():
        return [f"{LEDGER} is missing"], None
    rows = ledger_rows(ledger_path.read_text())
    for m in sorted(required_markers(root) - set(rows)):
        problems.append(
            f"`{m}` is required by a shipped check but is not on {LEDGER}: add it"
        )
    written = written_text(root)
    for m in rows:
        if m not in written:
            problems.append(
                f"`{m}` is on {LEDGER} but no script under scripts/zephyr/ writes it any "
                "more. An older release sharing the store workspace still checks for it; "
                "keep writing it (patch sets are additive)"
            )
    note = None
    if base_rows is None:
        note = "NOT VERIFIED: the ledger's history (no merge base with origin/main here)"
    else:
        for m in base_rows:
            if m not in rows:
                problems.append(
                    f"`{m}` was removed from {LEDGER}; the ledger only grows"
                )
    return problems, note


def self_test():
    with tempfile.TemporaryDirectory() as t:
        root = Path(t)
        (root / "config").mkdir()
        (root / "cmake").mkdir()
        (root / "scripts" / "zephyr").mkdir(parents=True)
        (root / "cmake" / "NanoRosBoardFacts.cmake").write_text(
            '"# nano-ros: board facts|why"\n"# nano-ros: staticlib only|why"\n'
        )
        (root / "scripts" / "zephyr" / "p.sh").write_text(
            "echo '# nano-ros: board facts'\necho '# nano-ros: staticlib only'\n"
        )
        (root / LEDGER).write_text("## ledger\n# nano-ros: board facts\n# nano-ros: staticlib only\n")
        rows = ["# nano-ros: board facts", "# nano-ros: staticlib only"]
        assert check(root, rows) == ([], None), check(root, rows)
        # A required marker missing from the ledger.
        (root / LEDGER).write_text("# nano-ros: board facts\n")
        p, _ = check(root, ["# nano-ros: board facts"])
        assert any("staticlib only" in x and "not on" in x for x in p), p
        # A ledger row no script writes any more.
        (root / LEDGER).write_text("\n".join(rows) + "\n")
        (root / "scripts" / "zephyr" / "p.sh").write_text("echo '# nano-ros: board facts'\n")
        p, _ = check(root, rows)
        assert any("no script" in x for x in p), p
        # A row removed against the base.
        (root / "scripts" / "zephyr" / "p.sh").write_text(
            "echo '# nano-ros: board facts'\necho '# nano-ros: staticlib only'\necho '# nano-ros: old'\n"
        )
        p, _ = check(root, rows + ["# nano-ros: old"])
        assert any("only grows" in x for x in p), p
        # No history: reported, not passed silently.
        _, note = check(root, None)
        assert note and "NOT VERIFIED" in note
    print("check-zephyr-patch-markers self-test: ok")


def main():
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        return 0
    self_test()
    problems, note = check(ROOT, base_ledger(ROOT))
    if problems:
        print("check-zephyr-patch-markers: FAIL", file=sys.stderr)
        for p in problems:
            print(f"  {p}", file=sys.stderr)
        return 1
    rows = ledger_rows((ROOT / LEDGER).read_text())
    msg = f"check-zephyr-patch-markers: OK — {len(rows)} marker(s), each still written"
    if note:
        msg += f"; {note}"
    print(msg)
    return 0


if __name__ == "__main__":
    sys.exit(main())
