---
guideline: 114
title: Before filing or calling a red flaky, check the fixture's age and rerun it solo
category: E
status: active
source: []
gate: convention
nets: []
incidents:
- 859
- 860
- 861
- 862
since: 2026-12
---

# GL-0114 — Before filing or calling a red flaky, check the fixture's age and rerun it solo

## Rule

Before filing an issue from a failing fixture, or calling a red flaky,
compare the artifact's mtime with the last commit of the code being blamed, and
rerun the single test solo. A QEMU red is always retested solo first.

## Why

A sweep, then a rebase, then reading the sweep is four ghost issues: issues
0859–0862 reproduced bugs already fixed, two with confident wrong root causes. A
60 s timeout under a 32-way build was 0.082 s alone.
