---
guideline: 134
title: A sched task's placement is authored or derived per task, through one predicate
category: C
status: active
source:
- rfc-0079
gate: convention
nets: []
incidents:
- 1426
since: 2026-12
---

# GL-0134 — A sched task's placement is authored or derived per task, through one predicate

## Rule

Whether a sched task's placement is authored is asked through
`nros_orchestration_ir::derive::placement_is_unauthored`, per task and target,
never by testing whether the whole `[tasks.*]` table is empty. An authored value
that displaces a derived rank is reported.

## Why

Three sites asked about the whole table, so one authored task disabled the
derivation for every other node, and three nodes ran at Zephyr priority 0 above
their transport, silently (issue 1426).

## How to apply

A sched task with no platform sub-table is an allocation request (RFC-0079).
A named task gets one priority, the most urgent member's, plus a `Degradation`
when members disagree.
