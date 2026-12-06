---
guideline: 31
title: Output markers live in `output.rs`
category: E
legacy:
- E7
status: active
source: []
gate:
- readiness-marker-literals
nets:
- git grep -nE '"Received:"|"I heard"|"Publishing:"' -- packages/testing/nros-tests/tests
incidents: []
since: 2026-12
---

# GL-0031 — Output markers live in `output.rs`

## Rule

Example nodes follow the stock ROS 2 demo output, and every output marker
lives in `nros-tests/src/output.rs`. Tests assert through the shared checker,
never an inline literal.

## Why

Inline literals drift from the examples' real output.
