# Phase 601 — RTOS real-time foundation

**Status (2026-12-10). OPEN: the RFC is on main (W1), the code inventory is done (W2), and the rules of every step except S4 to S6 are written (S1, S2, S3, S7, S8, and the composition theorem). S4 to S6 are drafted and reviewed (W6). The transport design (RFC-0150 section 6) is ruled in its three central points, with W11 to W14 to build it. No step is implemented against its rules yet: W4 to W9 and W11 to W13 do that.**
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

- **Status:** OPEN (in progress: drafted 2026-12-10, in review)
- **Owner:** nros 241. **Issue:** [#6052](https://github.com/NEWSLabNTU/nano-ros/issues/6052).
- RFC-0150: scope, goals G1 to G6, properties P1 to P5, the unit structure (paths ranked, callbacks
  dispatched), the steps S1 to S8, the composition theorem's shape and the evidence plan.
- **Acceptance:** the RFC and this phase doc are on main.

### W2 — Code inventory against the steps

- **Status:** DONE (2026-12-10): the table under "Code inventory" below; six gaps filed as #6064 to #6069.
- **Owner:** nros 241. **Issue:** [#6053](https://github.com/NEWSLabNTU/nano-ros/issues/6053).
- For each step, which code implements it today (`nros-orchestration-ir`: `callback_record`, `derive`,
  `mapper_input`, `levels`, `rtos_realizer`; the codegen `priority_record`; the executor), where it differs
  from the intended rule, and what is missing.
- **Acceptance:** a table in this doc covers every step, and every gap is a GitHub issue.

### W3 — S1 and S2 written in full

- **Status:** OPEN (drafted 2026-12-10, in review): RFC-0150 sections 3.1 and 3.2. W4 answered the open point: the executor
  does not check group exclusion at dispatch; it holds only because a group shares one level. S2 now has rule
  S2.R12 (a group keeps one level and core, or the build refuses) and states that as a precondition of L2.2 and
  L2.3. Executor defects filed: #6076, #6077.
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
  RTOS: native, backfilled or degraded). The ranking input is already shared with play_launch (`mapper_input`
  calls ros-launch-manifest's `derive`); the work is the projection from paths to callbacks instead of to
  nodes (#6064) and the realizer's missing dimensions (#6068).
- **Acceptance:** S4 to S6 written; callbacks ranked from their own paths; rule ids and tests as in W4.

### W6b — Bind a rank per callback at run time

- **Status:** OPEN (after W4)
- **Owner:** nros wtf. **Issue:** [#6075](https://github.com/NEWSLabNTU/nano-ros/issues/6075).
- The executor dispatches one rank per node today (`Executor::bind_node_rank`). Bind the per-callback urgency
  u(κ) from S4 instead, through the executor's ready set, the code generator that seeds ranks and the C and C++
  packs. Until this lands, S5 and S7 analyse each callback at its runtime-bound rank (the least u over its node),
  never at u(κ), so the analysis models what runs (S4.R6, from the W6 review on #6074).
- **Acceptance:** each callback dispatches at its own u(κ); a test shows two callbacks of one node at different
  ranks; S5 and S7 switch from the bound rank to u(κ) in the same change.

### W7 — S7: response-time analysis for RTOS dispatch

- **Status:** OPEN (rules drafted 2026-12-10 in RFC-0150 sections 3.3 and 3.7, with S3, because the two form one
  fixed point; the implementation follows W6)
- **Owner:** nros 241. **Issue:** [#6059](https://github.com/NEWSLabNTU/nano-ros/issues/6059).
- Response-time analysis for fixed priority between levels and run-to-completion within a level, citing the
  published ROS 2 executor analyses. Per-callback bounds feed ros-launch-manifest's chain composition. Every
  verdict carries its evidence (execution times measured or missing).
- S3 (arrival models propagated along topics, and the hop model, #6066) is written and implemented here too: S3
  needs S7's response times for output jitter, and S7 needs S3's arrival curves (holistic analysis).
- Two executor facts W4 confirmed (#6055): a level joins attributed arrivals mid-pass under the defaults, so S7 adds
  a pass only for the listed cases (XRCE/uORB slots, LET semantics or a narrow trigger, a slot already run, a gated
  slot); and every shipped runner holds the lock per callback, so P-lock holds (#6077 is for out-of-tree runners).
- **Acceptance:** the analysis is implemented with its lemmas cited and tested, and its verdicts carry evidence.

### W8 — Predictions validated on targets

- **Status:** OPEN (after W5 and W7)
- **Owner:** nros 175. **Issue:** [#6060](https://github.com/NEWSLabNTU/nano-ros/issues/6060).
- Run the golden examples on QEMU, and on boards where available, with tracing. Compare predicted response-time
  and chain bounds with observed maxima.
- **Acceptance:** a report per example; no observation exceeds its bound, or each one is filed as a soundness
  bug.

### W9 — S8: the assurance plan

- **Status:** OPEN (rules drafted 2026-12-10 in RFC-0150 section 3.8; the implementation follows W7)
- **Owner:** nros 241. **Issue:** [#6061](https://github.com/NEWSLabNTU/nano-ros/issues/6061).
- Every requirement gets its assurance mode (enforced by construction, enforced at run time, or monitored) with
  its mechanism and evidence. A safety image refuses a requirement with none.
- **Acceptance:** the plan is emitted per image and the refusal is tested.

### W10 — Lean oracle for S1 and S2

- **Status:** BLOCKED (on W4; parked and unassigned until it lands)
- **Issue:** [#6062](https://github.com/NEWSLabNTU/nano-ros/issues/6062).
- A small Lean model of S1 and S2 in a separate directory with its own CI, proving totality, determinism and
  coverage, and run as a test oracle against the Rust code.
- **Acceptance:** the proofs build in their own CI, and the oracle agrees with the Rust code on the generated
  corpus.

### W11 — Transport profile schema, the QoS lowering table and the build-time conformance check

- **Status:** OPEN
- **Issue:** [#6112](https://github.com/NEWSLabNTU/nano-ros/issues/6112). **Owner:** nros 118 (frees up as W4, W7 and W12 land).
- `[rmw.realtime]` in `nros-rmw.toml` and a link profile beside each link driver and the custom-transport
  vtable (RFC-0150 6.3, 6.4): component kinds, the lowering table per QoS policy and link class, tasks and
  locks, and knob references read from the build (6.6). The build-time check of every endpoint's requested QoS
  against the image's RMW and link.
- **Acceptance:** the schema validates for the four in-tree RMWs; a deliberately unsupported policy is a
  build-time finding naming node, policy, RMW and link; no knob value is restated in a profile.

### W12 — Transport conformance kit

- **Status:** OPEN
- **Issue:** [#6113](https://github.com/NEWSLabNTU/nano-ros/issues/6113). **Owner:** nros 175, after G10 (pairs with W8).
- One harness that drives any transport component through its interface and records evidence per claim
  (declared, tested, measured; RFC-0150 6.7).
- **Acceptance:** it runs against one shipped RMW and one custom transport on the vtable.

### W13 — First transport profiles

- **Status:** OPEN (after W11 and W12)
- **Issue:** [#6114](https://github.com/NEWSLabNTU/nano-ros/issues/6114). **Owner:** nros 133, after W5.
- XRCE-DDS over serial first (polled by the executor, the simplest), then zenoh-pico over CAN (fragmentation
  and the shared-medium analysis).
- **Acceptance:** both pass the conformance kit at least at the tested level; golden hop and shared-bus bounds
  match the derivation.

### W14 — Contract keys the transport needs

- **Status:** OPEN
- **Issue:** [#6115](https://github.com/NEWSLabNTU/nano-ros/issues/6115). **Owner:** nros 241.
- Proposals to ros-launch-manifest: a link's most consecutive losses, a relay's facts, and background traffic
  on a shared medium.
- **Acceptance:** filed on ros-launch-manifest, outcome recorded here.

## Code inventory (W2, 2026-12-10)

Read on `main` at the time of writing. Paths are under `packages/core/nros-orchestration-ir/src/` unless named.

| Step | What implements it today | Matches the intended rule? | Gap |
|---|---|---|---|
| S1 callbacks and releases | `callback_record.rs`: one record per timer, subscription, service server, client response and action endpoint; release periodic / sporadic / served / unanalysable with its source; D = least `max_latency` of the paths the callback runs; C = sum of their bounds; refusal of unanalysable inputs on a safety image (`check_model`) | Mostly. The path-to-callback map is implicit (inside the D and C computation), not an output | Action endpoints always unanalysable: no release key in the grammar ([#6069](https://github.com/NEWSLabNTU/nano-ros/issues/6069)) |
| S2 dispatch structure | callback groups from code plus model bindings (`entry_groups.rs`, one map for all three build roads); blocking per node in `rtos_realizer.rs` (`blocking_us`, exclusive siblings) and per band in `levels.rs` (run-to-completion) | No single model of callback, group, executor, level, task and core | Two blocking terms, not composed ([#6065](https://github.com/NEWSLabNTU/nano-ros/issues/6065)) |
| S3 arrival models | none beyond the keys on each input | No | No propagation along topics ([#6066](https://github.com/NEWSLabNTU/nano-ros/issues/6066)) |
| S4 ranking to callbacks | `mapper_input.rs` is now an adapter around ros-launch-manifest's `derive`, the same derivation play_launch uses; `rtos_realizer::dense_node_ranks` and `levels::node_ranks` project the ranking per **node** | Partly: one ranking input is already shared; the projection is per node, not per callback | Callbacks of one node share one rank ([#6064](https://github.com/NEWSLabNTU/nano-ros/issues/6064)) |
| S5 levels and budgets | `levels.rs`: one band per rank, merged with execution times by a dynamic program over band boundaries, capped by `max_levels`, pins for authored tasks, equal priorities merged on time-slicing kernels | Yes, over node ranks | Inherits S4's node granularity |
| S6 realization | `rtos_realizer.rs`: `SchedCaps` per target; urgency, activation, deadline and budget realized as native, backfilled or degraded | Partly | No non-preemptive scope and no placement requested ([#6068](https://github.com/NEWSLabNTU/nano-ros/issues/6068)) |
| S7 analysis | `levels::response_time`: fixed-priority preemption-threshold response time (Wang and Saksena 1999) over the level-i busy period | Partly: used only to decide band merges | No per-callback verdict, no RTOS-side chain bound, transport not counted ([#6067](https://github.com/NEWSLabNTU/nano-ros/issues/6067)) |
| S8 assurance plan | only the safety-image refusal of unanalysable inputs | No | W9 |

Correction to W6's scope: replacing `mapper_input` with ros-launch-manifest's `derive` is already done (the module's own header says so); W6 keeps S4 to S6, centred on #6064.

## Acceptance for the phase

Every step S1 to S8 of RFC-0150 has its rules written, its code tied to them by rule id and its lemmas
evidenced; the analysis gives per-callback and end-to-end bounds with evidence tags; the predictions hold on
targets; and every requirement of an image has an assurance mode or is refused or reported.
