---
guideline: 10
title: Dead code is removed, not allowed
category: B
legacy:
- B4
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0010 — Dead code is removed, not allowed

## Rule

Dead code is deleted, not silenced with `#[allow(dead_code)]`, and an
`_unused` name carries a comment saying why it stays.

## Why

Silenced dead code is maintained forever by people who cannot tell it is
dead.
