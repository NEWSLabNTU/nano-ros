---
guideline: 25
title: Tests never compile; they resolve prebuilt fixtures and check staleness
category: E
legacy:
- E1
status: active
source: []
gate: convention
nets:
- git grep -nE 'Command::new\("(cargo|cmake|west|idf.py)"' -- packages/testing
incidents:
- 148
- 164
- 196
since: 2026-12
---

# GL-0025 — Tests never compile; they resolve prebuilt fixtures and check staleness

## Rule

A test never runs `cargo`, `cmake`, `idf.py` or `west build`. It resolves
a fixture built before the run, checks it is not stale, and fails toward the
build recipe when it is missing or stale.

## Why

A compiling test is slow and hides build failures as test failures; a
consumer that skips the staleness probe runs a museum binary (issues
0148/0164/0196).

## How to apply

Version probes (`is_*_available`) are fine, as are documented
compile-check fixture cells. For a new fixture resolver, read that it reaches
the staleness probe (`require_prebuilt_binary` and the
`*-fixture-stale.sh` class).

A test that cannot find its fixture fails the way GL-0026 says.

A "must it FAIL to compile?" check follows the same rule: a `*-verdict`
fixture row records the exit code and stderr, and the test asserts them (issue
1620).
