# Phase 601 — RTOS real-time foundation

**Status (2026-12-10). OPEN: the RFC is drafted (W1); W2 and W3 are next, and W4 to W6 start once W3 is reviewed.**
Implements [RFC-0150](../design/0150-rtos-realtime-foundation.md). Tracking issue:
[#6051](https://github.com/NEWSLabNTU/nano-ros/issues/6051); each work item below is a sub-issue of it.

## Why

nano-ros already turns a contract into RTOS scheduling: the callback record and preemption levels of
[RFC-0108](../design/0108-executor-preemption-levels.md), the RTOS mapper of
[RFC-0052](../design/0052-system-model-rtos-mapper.md) and the realizer's per-port capability record. What is
missing is the chain written down as one derivation, with rules and properties that the code can be checked
against, and the analysis that turns it into per-callback, end-to-end and reliability bounds with an assurance
mode for every requirement. RFC-0150 states that chain; this phase writes its rules, ties the code to them,
verifies them and adds the missing analysis.

## Scope

- In: the RTOS ports (Zephyr, FreeRTOS, ThreadX, NuttX), the POSIX host port as a port, the executor and the
  RTOS realizer.
- Out: the Linux runtime (play_launch's), the runtime-agnostic contract theory (ros-launch-manifest's), and the
  transport design (RFC-0150 section 6, deferred by the user).

## Work items

The owners are the manager's assignment of 2026-12-10.

### W1 — The RFC and this phase doc

- **Status:** IN PROGRESS
- **Owner:** nros 241. **Issue:** [#6052](https://github.com/NEWSLabNTU/nano-ros/issues/6052).
- RFC-0150: scope, goals G1 to G6, properties P1 to P5, the unit structure (paths ranked, callbacks
  dispatched), the steps S1 to S8, the composition theorem's shape and the evidence plan.
- **Acceptance:** the RFC and this phase doc are on main.

### W2 — Code inventory against the steps

- **Status:** OPEN
- **Owner:** nros 241. **Issue:** [#6053](https://github.com/NEWSLabNTU/nano-ros/issues/6053).
- For each step, which code implements it today (`nros-orchestration-ir`: `callback_record`, `derive`,
  `mapper_input`, `levels`, `rtos_realizer`; the codegen `priority_record`; the executor), where it differs
  from the intended rule, and what is missing.
- **Acceptance:** a table in this doc covers every step, and every gap is a GitHub issue.

### W3 — S1 and S2 written in full

- **Status:** OPEN
- **Owner:** nros 241. **Issue:** [#6054](https://github.com/NEWSLabNTU/nano-ros/issues/6054).
- The rules of S1 (SystemModel to paths and callbacks with release models, and the path-to-callback map) and
  S2 (callbacks to the dispatch structure and its blocking relations): numbered rules, totality, lemmas,
  evidence and the implementing code.
- **Acceptance:** both sections complete in RFC-0150 and reviewed.

### W4 — Rule ids in code and property tests for S1 and S2

- **Status:** OPEN (starts after W3)
- **Owner:** nros wtf. **Issue:** [#6055](https://github.com/NEWSLabNTU/nano-ros/issues/6055).
- Rule ids in the implementing code; proptest generators of SystemModels; property tests for totality,
  determinism, coverage, the projection never lowering urgency, and no hidden concurrency.
- **Acceptance:** the tests run in the gate lane and pass, or each failure is filed as a finding.

### W5 — Golden worked examples

- **Status:** OPEN (starts after W3)
- **Owner:** nros 133. **Issue:** [#6056](https://github.com/NEWSLabNTU/nano-ros/issues/6056).
- About ten small systems with every step's expected output: a timer chain, a chain through `sync:`, a service
  call, a path with several inputs, a callback shared by two chains, and a safety image with an unbounded input
  that must be refused.
- **Acceptance:** the examples run as tests and RFC-0150 cites them.

### W6 — S4 to S6 written and tested

- **Status:** OPEN (starts after W3)
- **Owner:** nros 139. **Issue:** [#6058](https://github.com/NEWSLabNTU/nano-ros/issues/6058).
- S4 (path ranking to callback urgency and deadline), S5 (preemption levels and budgets), S6 (realization per
  RTOS: native, backfilled or degraded). `nros-orchestration-ir`'s own `mapper_input` is replaced by
  ros-launch-manifest's `derive`, so nano-ros and play_launch rank from the same facts.
- **Acceptance:** S4 to S6 written; one ranking input shared with play_launch; rule ids and tests as in W4.

### W7 — S7: response-time analysis for RTOS dispatch

- **Status:** OPEN (after W6)
- **Owner:** nros 241. **Issue:** [#6059](https://github.com/NEWSLabNTU/nano-ros/issues/6059).
- Response-time analysis for fixed priority between levels and run-to-completion within a level, citing the
  published ROS 2 executor analyses. Per-callback bounds feed ros-launch-manifest's chain composition. Every
  verdict carries its evidence (execution times measured or missing).
- **Acceptance:** the analysis is implemented with its lemmas cited and tested, and its verdicts carry evidence.

### W8 — Predictions validated on targets

- **Status:** OPEN (after W5 and W7)
- **Owner:** nros 175. **Issue:** [#6060](https://github.com/NEWSLabNTU/nano-ros/issues/6060).
- Run the golden examples on QEMU, and on boards where available, with tracing. Compare predicted response-time
  and chain bounds with observed maxima.
- **Acceptance:** a report per example; no observation exceeds its bound, or each one is filed as a soundness
  bug.

### W9 — S8: the assurance plan

- **Status:** OPEN (after W7)
- **Owner:** nros 241. **Issue:** [#6061](https://github.com/NEWSLabNTU/nano-ros/issues/6061).
- Every requirement gets its assurance mode (enforced by construction, enforced at run time, or monitored) with
  its mechanism and evidence. A safety image refuses a requirement with none.
- **Acceptance:** the plan is emitted per image and the refusal is tested.

### W10 — Lean oracle for S1 and S2

- **Status:** PARKED (until W4 lands; unassigned)
- **Issue:** [#6062](https://github.com/NEWSLabNTU/nano-ros/issues/6062).
- A small Lean model of S1 and S2 in a separate directory with its own CI, proving totality, determinism and
  coverage, and run as a test oracle against the Rust code.
- **Acceptance:** the proofs build in their own CI, and the oracle agrees with the Rust code on the generated
  corpus.

## Acceptance for the phase

Every step S1 to S8 of RFC-0150 has its rules written, its code tied to them by rule id and its lemmas
evidenced; the analysis gives per-callback and end-to-end bounds with evidence tags; the predictions hold on
targets; and every requirement of an image has an assurance mode or is refused or reported.
