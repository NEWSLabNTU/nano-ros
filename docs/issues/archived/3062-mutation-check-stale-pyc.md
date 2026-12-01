---
id: 3062
title: "A mutation check that edits a Python module and loads it with importlib can run a stale .pyc, so its mutant reads as caught or missed falsely"
status: resolved
resolved: 2026-12-01
type: tech-debt
severity: low
area: [ci, gates]
related: [3060]
found: 2026-12-01
---

**Found by** nros 139 while mutation-testing the issue 3060 fix.

## What happens

Python validates a cached `__pycache__/<module>.cpython-*.pyc` against its
source by the source's **mtime in whole seconds and its size**. So if a
mutation:

1. edits a `.py` file without changing its size (`==` to `!=`),
2. loads it through `importlib` (`spec_from_file_location`, `import`), which
   writes the `.pyc`, and
3. restores the original within the same second,

then the `.pyc` still matches the restored source, and every later importlib
load runs the **mutant**. A script run directly as `__main__` never reads a
`.pyc`, so the same file passes when run alone and fails when another script
imports it.

Measured on 2026-12-01: `scripts/knob-delivery-fixture.py` was mutated
(`diff_derived(...) == 0` to `!= 0`), the island gate was run, and the file
was restored with `cp`. From then on `check-island-snapshot-inputs`, which
loads the fixture with `spec_from_file_location`, failed with "a moved
derived count was not reported", while `knob-delivery-fixture.py
--self-test` passed. Deleting `scripts/__pycache__/knob-delivery-fixture.cpython-310.pyc`
cleared it. It cost a refused pre-push and a false lead.

## Why it matters

Mutation evidence is how this repository shows a gate can fail. A stale
`.pyc` corrupts it in both directions:

- **Missed falsely:** the restored original still runs the mutant. A green
  baseline reads red, which looks like a real defect, as it did here.
- **Caught falsely:** a mutant that should survive is "caught" because an
  earlier mutant's bytecode is what runs. A mutation check can then pass a
  gate that cannot fail.

`PYTHONDONTWRITEBYTECODE` and `sys.dont_write_bytecode` are set nowhere in
the tree today.

## Fix

- Every committed mutation helper that edits a Python file in place and then
  loads it sets `sys.dont_write_bytecode = True` (or runs its children with
  `PYTHONDONTWRITEBYTECODE=1`), or removes that module's `.pyc` after each
  mutation and after the restore.
- Sweep the scripts that mutate a `.py` and load it through `importlib`.
  Around 30 scripts under `scripts/` mention mutants and load Python; the
  sweep separates those that mutate a Python module in place from those that
  mutate data. Put the sweep command in the commit.
- Write the rule down where agents read mutation advice (AGENTS.md test
  pitfalls): after a hand-run mutation of an importlib-loaded module, delete
  its `.pyc` before trusting the next result.

## Resolved (2026-12-01)

Fixed by the PR that archives this file.

- `scripts/mutant.py <file> --replace OLD NEW -- <check>` is the one way to
  mutate a Python source. It runs the baseline, applies the edit (each OLD
  must occur exactly once), and runs the check with
  `PYTHONDONTWRITEBYTECODE=1`. It drops the module's `.pyc` before the edit,
  after it and on restore, always restores byte for byte, and prints CAUGHT
  or SURVIVED. Its self-test reproduces this hazard deterministically as its
  control (explicit mtimes: the raw restore runs the mutant's bytecode) and
  shows the tool immune to it.
- `check-mutation-via-helper` (fast line) refuses a tracked script that
  edits a `.py` in place (`sed -i`, a backup copy, `shutil.copy`) and runs
  the tool's self-test on every run. It found zero sites when it landed.
- GL-0155 states the rule (`docs/guidelines/0155-mutate-python-through-helper.md`).
- Survey: all 68 committed `importlib` path loads target fixed in-tree
  modules, and the scripts that copy scripts into temp trees never edit and
  re-run them. The exposure was hand-run mutation, which the tool and
  GL-0155 address.
