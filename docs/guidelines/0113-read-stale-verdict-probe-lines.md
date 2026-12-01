---
guideline: 113
title: Read a STALE verdict's `probe:` and NOT RUN lines before believing it
category: E
status: active
source: []
gate:
- staleness-probe-exemptions
nets: []
incidents:
- 445
- 444
- 442
since: 2026-12
---

# GL-0113 — Read a STALE verdict's `probe:` and NOT RUN lines before believing it

## Rule

Before acting on a STALE fixture verdict, read the `probe:` and NOT RUN lines
it prints; a repeat count of `x2+` means suspect the probe. Probe exemptions have
one spelling, `exempt_probe_input`.

## Why

A STALE verdict is absorbing: the fixture never launches, so whatever it
would have done is replaced by a message that explains itself (issue 0444 hid
behind 0442).

## How to apply

`just fixture-staleness` lists every coordinate producing no runtime
result.
