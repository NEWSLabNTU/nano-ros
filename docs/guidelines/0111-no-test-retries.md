---
guideline: 111
title: 'No test retries: fix the start race'
category: E
status: active
source: []
gate:
- nextest-no-retries
- gate-tests-nextest
- cffi-tests-serial
nets: []
incidents:
- 2221
- '#6376'
since: 2026-12
---

# GL-0111 — No test retries: fix the start race

## Rule

A flaky start is a start race to fix, never re-rolled: `.config/nextest.toml`
holds no `retries`, and a library retry is designed from the library's goal,
never sized so a test passes.

## Why

Maintainer ruling, 2026-11-02. Fix the readiness edge or narrow the test
group's `max-threads` (open races: issue 2221).
