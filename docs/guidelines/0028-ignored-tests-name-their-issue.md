---
guideline: 28
title: Every ignored test names its reason and issue
category: E
legacy:
- E4
status: active
source: []
gate: convention
nets:
- git grep -n '#\[ignore' -- packages/testing
incidents: []
since: 2026-12
---

# GL-0028 — Every ignored test names its reason and issue

## Rule

Every `#[ignore]` names its reason and a tracked issue, and a QEMU red is
retested solo before it is called flaky.

## Why

An unexplained ignore is permanent; a red called flaky without a solo
retest is often a real failure under load.

## How to apply

Historical instances: issue 0035, phase-226.
