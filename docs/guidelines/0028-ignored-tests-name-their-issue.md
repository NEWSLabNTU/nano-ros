---
guideline: 28
title: Every ignored test names its reason and issue
category: E
legacy:
- E4
status: active
source: []
gate:
- nros-tests-ignore-reasons
nets:
- git grep -n '#\[ignore' -- packages/testing
incidents: []
since: 2026-12
---

# GL-0028 — Every ignored test names its reason and issue

## Rule

Every `#[ignore]` names its reason and a tracked issue.

## Why

An unexplained ignore is permanent: nobody can tell when it may be lifted.

## How to apply

Retesting a red before calling it flaky is GL-0114.

Historical instances: issue 0035, phase-226.
