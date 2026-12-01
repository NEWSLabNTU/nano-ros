#!/usr/bin/env python3
"""check-mutation-via-helper: a committed script mutates a Python source only
through `scripts/mutant.py` (issue 3062).

A same-size edit of a `.py` that something loads with `importlib`, restored
within the same second, leaves a `__pycache__` `.pyc` that still validates, so
later loads run the mutant: a restored original reads red, or a later mutant
reads as caught by an earlier one's bytecode. `scripts/mutant.py` disables
bytecode for the command it runs and drops the module's `.pyc` around the
edit. A script that edits a Python source in place itself has none of that.

This refuses, in every tracked script, justfile and workflow, the shapes of a
hand-rolled in-place edit of a Python source:

  - `sed -i ... <x>.py`
  - a backup named `<x>.py.bak` / `<x>.py.orig`
  - `shutil.copy`/`copy2` of a `.py`

A line may carry `# mutant-ok: <reason>` for a real exception (none today).
Runs `scripts/mutant.py`'s self-test on every run: it reproduces the
stale-bytecode hazard as its control and shows the tool is immune to it.
"""

import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

PATTERNS = (
    ("sed -i on a .py", re.compile(r"\bsed\s+(?:-[A-Za-z]*\s+)*-i\b[^\n|;]*\.py\b")),
    ("a .py backup", re.compile(r"\.py\.(?:bak|orig)\b")),
    ("shutil.copy of a .py", re.compile(r"shutil\.copy2?\([^)\n]*\.py\b")),
)
WAIVER = "mutant-ok:"
SELF = ("scripts/mutant.py", "scripts/check/check-mutation-via-helper.py")


def tracked():
    out = subprocess.run(
        ["git", "ls-files", "--", "scripts", "just", "justfile", "tests", ".github/workflows"],
        cwd=ROOT, capture_output=True, text=True, check=True).stdout.split()
    return [p for p in out
            if p.endswith((".py", ".sh", ".just", ".yml", ".yaml")) or p == "justfile"]


def scan_text(text):
    """[(lineno, what)] for every refused shape in `text`."""
    hits = []
    for n, line in enumerate(text.splitlines(), 1):
        if WAIVER in line:
            continue
        for what, rx in PATTERNS:
            if rx.search(line):
                hits.append((n, what))
    return hits


def self_test():
    failures = 0
    cases = [
        ("sed -i 's/==/!=/' scripts/x.py\n", 1),
        ("cp scripts/x.py scripts/x.py.bak\n", 1),
        ("shutil.copy(src, 'm.py')\n", 1),
        ("sed -i 's/a/b/' notes.txt\n", 0),
        ("python3 scripts/mutant.py scripts/x.py --replace a b -- true\n", 0),
        ("sed -i 's/==/!=/' x.py  # mutant-ok: a temp copy no one imports\n", 0),
    ]
    for text, want in cases:
        if len(scan_text(text)) != want:
            print("check-mutation-via-helper self-test: %r gave %d hit(s), want %d"
                  % (text, len(scan_text(text)), want))
            failures += 1
    spec_path = os.path.join(ROOT, "scripts", "mutant.py")
    rc = subprocess.run([sys.executable, spec_path, "--self-test"],
                        capture_output=True, text=True)
    if rc.returncode != 0:
        print("check-mutation-via-helper self-test: scripts/mutant.py --self-test failed:\n"
              + rc.stdout + rc.stderr)
        failures += 1
    return failures


def main():
    if self_test():
        return 1
    bad = []
    for rel in tracked():
        if rel in SELF:
            continue
        try:
            with open(os.path.join(ROOT, rel), encoding="utf-8", errors="replace") as fh:
                text = fh.read()
        except OSError:
            continue
        bad += ["%s:%d: %s" % (rel, n, what) for n, what in scan_text(text)]
    if bad:
        print("check-mutation-via-helper: %d in-place edit(s) of a Python source outside "
              "scripts/mutant.py:" % len(bad))
        for b in bad:
            print("  " + b)
        print("  Run the mutation through `scripts/mutant.py <file> --replace OLD NEW -- <check>`,"
              "\n  which disables bytecode and drops the module's .pyc, so a stale .pyc cannot"
              "\n  run the mutant after the restore. A real exception carries"
              " `# mutant-ok: <reason>`.")
        return 1
    print("check-mutation-via-helper: OK (no in-place edit of a Python source outside "
          "scripts/mutant.py; its stale-bytecode control holds)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
