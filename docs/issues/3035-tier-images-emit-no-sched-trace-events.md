---
id: 3035
title: "A tier image emits no scheduling trace events (28..31): its executors share level 0, so the task field would collide"
status: open
type: limitation
severity: low
area: [runtime, tracing]
found: 2026-11-29
related: [rfc-0142, phase-575, phase-578]
---

## What happens

RFC-0142 D1 (amended 2026-11-29) gives the trace four scheduling events: job
released (28), job complete (29), budget exhausted (30) and budget
replenished (31). Each carries the sched task's LEVEL in its top 8 bits, and
the timeline converter draws them on that task's track.

That is only an identity in a LEVEL image, where one executor serves every
sched task and each task has its own level. A TIER image runs one executor per
task. Each of those executors is its own level 0, so all of their events would
name task 0, and the converter would draw every task's jobs on one track.

So a tier image emits none of the four:
- The executor emits 28 and 29 only once the image has levels
  (`level_liveness::level_count() > 0`).
- The FreeRTOS port's older, levelless runner hands the budget server no
  level (`NROS_FREERTOS_BUDGET_NO_LEVEL`). Its server still throttles the
  task, but it emits no 30 or 31 and posts no overrun.

The image's callbacks and other violations are still traced. Only the job and
budget tracks are missing.

## Why it is not fixed here

A tier image's executor has no task id at all, today. Giving it one is a
change to how tier images are built. Until then, emitting nothing is better
than emitting events that draw on the wrong track: a timeline with a gap is
read correctly, and one that credits a task with another's jobs is not.

## Fix direction (not decided)

- Each tier executor gets a task id from its runner
  (`Executor::set_trace_task(id)`, say), drawn from the image's sched task
  table. The events carry it instead of the level.
- The converter (phase-578 W11) maps it to a name the same way it maps a
  level.

## Related

- [RFC-0142](../design/0142-executor-trace-timeline.md) D1: the limitation,
  recorded.
- [phase-575](../roadmap/phase-575-r5f-out-of-tree-board.md) W5: the
  emitters.
- [phase-578](../roadmap/phase-578-ux-parity-with-peer-toolchains.md) W11:
  the converter.
