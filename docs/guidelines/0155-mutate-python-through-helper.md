---
guideline: 155
title: A Python source is mutated only through scripts/mutant.py
category: K
legacy: []
status: active
source: []
gate:
- mutation-via-helper
nets: []
incidents:
- 3062
since: 2026-12
---

# GL-0155 — A Python source is mutated only through scripts/mutant.py

## Rule

To prove a check catches a defect in a Python source, mutate it with
`scripts/mutant.py <file> --replace OLD NEW -- <check>`, never with `sed -i`,
a backup copy or a hand edit. The tool runs the baseline, applies the edit,
runs the check with bytecode disabled and the module's `.pyc` dropped, always
restores, and prints CAUGHT or SURVIVED.

## Why

Python trusts a cached `__pycache__/*.pyc` while its source has the same size
and the same mtime in whole seconds. A same-size edit (`==` → `!=`) restored
within the same second leaves bytecode that still validates, so every later
`importlib` load runs the mutant. The evidence then lies both ways: the
restored original reads red, or a later mutant reads as caught by an earlier
one's bytecode. A script run directly as `__main__` never reads its `.pyc`, so
the file passes alone and fails when imported.

## How to apply

If you did mutate by hand, delete the module's `.pyc` before trusting the
next result.

## Incidents

- 3062: a restored `knob-delivery-fixture.py` read red through the island gate.
