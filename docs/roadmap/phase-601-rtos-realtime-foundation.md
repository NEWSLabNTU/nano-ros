# Phase 601 — RTOS real-time foundation

**Tracking:** #6051

Progress: see the tracking issue #6051

History (2026-12-10): the user ruled the transport design (RFC-0150 section 6) in its three central points: node QoS, system requirements and the derived realization are separate views, and guarantees rest only on the realization.

Implements [RFC-0150](../design/0150-rtos-realtime-foundation.md). Tracking issue:
[#6051](https://github.com/nano-ros-project/nano-ros/issues/6051); each work item below is a sub-issue of it.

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

- **Owner:** nros 241. **Issue:** [#6052](https://github.com/nano-ros-project/nano-ros/issues/6052).
- RFC-0150: scope, goals G1 to G6, properties P1 to P5, the unit structure (paths ranked, callbacks
  dispatched), the steps S1 to S8, the composition theorem's shape and the evidence plan.
- **Acceptance:** the RFC and this phase doc are on main.

### W2 — Code inventory against the steps

- **Owner:** nros 241. **Issue:** [#6053](https://github.com/nano-ros-project/nano-ros/issues/6053).
- For each step, which code implements it today (`nros-orchestration-ir`: `callback_record`, `derive`,
  `mapper_input`, `levels`, `rtos_realizer`; the codegen `priority_record`; the executor), where it differs
  from the intended rule, and what is missing.
- **Acceptance:** a table in this doc covers every step, and every gap is a GitHub issue.

### W3 — S1 and S2 written in full

  does not check group exclusion at dispatch; it holds only because a group shares one level. S2 now has rule
  S2.R12 (a group keeps one level and core, or the build refuses) and states that as a precondition of L2.2 and
  L2.3. Executor defects filed: #6076, #6077.
- **Owner:** nros 241. **Issue:** [#6054](https://github.com/nano-ros-project/nano-ros/issues/6054).
- The rules of S1 (SystemModel to paths and callbacks with release models, and the path-to-callback map) and
  S2 (callbacks to the dispatch structure and its blocking relations): numbered rules, totality, lemmas,
  evidence and the implementing code.
- **Acceptance:** both sections complete in RFC-0150 and reviewed.

### W4 — Rule ids in code and property tests for S1 and S2

- **Owner:** nros wtf. **Issue:** [#6055](https://github.com/nano-ros-project/nano-ros/issues/6055).
- Rule ids in the implementing code; proptest generators of SystemModels; property tests for totality,
  determinism, coverage, the projection never lowering urgency, and no hidden concurrency.
- **Acceptance:** the tests run in the gate lane and pass, or each failure is filed as a finding.

### W5 — Golden worked examples

- **Owner:** nros 133. **Issue:** [#6056](https://github.com/nano-ros-project/nano-ros/issues/6056).
- About ten small systems with every step's expected output: a timer chain, a chain through `sync:`, a service
  call, a path with several inputs, a callback shared by two chains, and a safety image with an unbounded input
  that must be refused.
- **Acceptance:** the examples run as tests and RFC-0150 cites them.

### W6 — S4 to S6 written and tested

- **Owner:** nros 139. **Issue:** [#6058](https://github.com/nano-ros-project/nano-ros/issues/6058).
- S4 (path ranking to callback urgency and deadline), S5 (preemption levels and budgets), S6 (realization per
  RTOS: native, backfilled or degraded). The ranking input is already shared with play_launch (`mapper_input`
  calls ros-launch-manifest's `derive`); the work is the projection from paths to callbacks instead of to
  nodes (#6064) and the realizer's missing dimensions (#6068).
- S2.R13 (RFC-0150 9.15), [#6153](https://github.com/nano-ros-project/nano-ros/issues/6153): core placement on multicore targets by an analysis-gated heuristic,
  replacing the realizer's worst-fit packing by utilisation. Units are placed most urgent first, ties by
  largest C/T, onto the least-utilised core where the levels analysis still passes; an exclusive group is one
  unit. It needs the board's core count in `SchedCaps.n_cores`, which no road sets today.
- **Acceptance:** S4 to S6 written; callbacks ranked from their own paths; rule ids and tests as in W4; a
  placement test where utilisation-only packing is unschedulable and the analysis-gated rule is not.

### W6b — Bind a rank per callback at run time

- **Owner:** nros wtf. **Issue:** [#6075](https://github.com/nano-ros-project/nano-ros/issues/6075).
- The executor dispatches one rank per node today (`Executor::bind_node_rank`). Bind the per-callback urgency
  u(κ) from S4 instead, through the executor's ready set, the code generator that seeds ranks and the C and C++
  packs. Until this lands, S5 and S7 analyse each callback at its runtime-bound rank (the least u over its node),
  never at u(κ), so the analysis models what runs (S4.R6, from the W6 review on #6074).
- **Acceptance:** each callback dispatches at its own u(κ); a test shows two callbacks of one node at different
  ranks; S5 and S7 switch from the bound rank to u(κ) in the same change.

### W7 — S7: response-time analysis for RTOS dispatch

  fixed point; the implementation follows W6)
- **Owner:** nros 241. **Issue:** [#6059](https://github.com/nano-ros-project/nano-ros/issues/6059).
- Response-time analysis for fixed priority between levels and run-to-completion within a level, citing the
  published ROS 2 executor analyses. Per-callback bounds feed ros-launch-manifest's chain composition. Every
  verdict carries its evidence (execution times measured or missing).
- S3 (arrival models propagated along topics, and the hop model, #6066) is written and implemented here too: S3
  needs S7's response times for output jitter, and S7 needs S3's arrival curves (holistic analysis).
- Two executor facts W4 confirmed (#6055): a level joins attributed arrivals mid-pass under the defaults, so S7 adds
  a pass only for the listed cases (XRCE/uORB slots, LET semantics or a narrow trigger, a slot already run, a gated
  slot); and every shipped runner holds the lock per callback, so P-lock holds (#6077 is for out-of-tree runners).
- S5.R12 (RFC-0150 9.15), [#6152](https://github.com/nano-ros-project/nano-ros/issues/6152): when the chain-aware level order misses, search for a feasible order with
  Audsley's assignment in the infeasible arm of `derive_levels`, then merge bands again on the new order. It
  sits here because its trigger is an S7 miss.
- S7.R2b, [#6155](https://github.com/nano-ros-project/nano-ros/issues/6155): an executor-served callback interferes as (Q, P) plus one carried-in job, matching the
  overrun debt the executor's server now carries ([#5786](https://github.com/nano-ros-project/nano-ros/issues/5786)). A kernel-served one stays (Q, P).
- An EDF level gets its verdict from the non-preemptive EDF processor-demand test inside the supply the more
  urgent levels leave (S7.R3; the one weak point of 9.14 without a rule yet).
- **Acceptance:** the analysis is implemented with its lemmas cited and tested, and its verdicts carry evidence;
  the order search finds an order exactly when a brute-force search does, for up to 6 levels.

### W8 — Predictions validated on targets

- **Owner:** nros 175. **Issue:** [#6060](https://github.com/nano-ros-project/nano-ros/issues/6060).
- Run the golden examples on QEMU, and on boards where available, with tracing. Compare predicted response-time
  and chain bounds with observed maxima.
- **Acceptance:** a report per example; no observation exceeds its bound, or each one is filed as a soundness
  bug.

### W9 — S8: the assurance plan

- **Owner:** nros 241. **Issue:** [#6061](https://github.com/nano-ros-project/nano-ros/issues/6061).
- Every requirement gets its assurance mode (enforced by construction, enforced at run time, or monitored) with
  its mechanism and evidence. A safety image refuses a requirement with none.
- **Acceptance:** the plan is emitted per image and the refusal is tested.

### W10 — Lean oracle for S1 and S2

- **Issue:** [#6062](https://github.com/nano-ros-project/nano-ros/issues/6062).
- A small Lean model of S1 and S2 in a separate directory with its own CI, proving totality, determinism and
  coverage, and run as a test oracle against the Rust code.
- **Acceptance:** the proofs build in their own CI, and the oracle agrees with the Rust code on the generated
  corpus.

### W11 — Transport profile schema, the QoS lowering table and the build-time conformance check

- **Issue:** [#6112](https://github.com/nano-ros-project/nano-ros/issues/6112). **Owner:** nros 118 (frees up as W4, W7 and W12 land).
- `[rmw.realtime]` in `nros-rmw.toml` and a link profile beside each link driver and the custom-transport
  vtable (RFC-0150 6.3, 6.4): component kinds, the lowering table per QoS policy and link class, tasks and
  locks, and knob references read from the build (6.6). The build-time check of every endpoint's requested QoS
  against the image's RMW and link.
- **Acceptance:** the schema validates for the four in-tree RMWs; a deliberately unsupported policy is a
  build-time finding naming node, policy, RMW and link; no knob value is restated in a profile.

### W12 — Transport conformance kit

- **Issue:** [#6113](https://github.com/nano-ros-project/nano-ros/issues/6113). **Owner:** nros 175, after G10 (pairs with W8).
- One harness that drives any transport component through its interface and records evidence per claim
  (declared, tested, measured; RFC-0150 6.7).
- **Acceptance:** it runs against one shipped RMW and one custom transport on the vtable.

### W13 — First transport profiles

- **Issue:** [#6114](https://github.com/nano-ros-project/nano-ros/issues/6114). **Owner:** nros 133, after W5.
- XRCE-DDS over serial first (polled by the executor, the simplest), then zenoh-pico over CAN (fragmentation
  and the shared-medium analysis).
- S3.R8 (RFC-0150 9.15), [#6154](https://github.com/nano-ros-project/nano-ros/issues/6154): where every stage of a hop states a rate-latency service curve, the hop's
  delay is bounded on the stages composed first, so the message burst is paid once; a stage with no curve keeps
  the per-stage sum. The curves are a profile field (W11), filled here.
- **Acceptance:** both pass the conformance kit at least at the tested level; golden hop and shared-bus bounds
  match the derivation, and the composed hop bound never exceeds the per-stage sum.

### W14 — Contract keys the transport needs

- **Issue:** [#6115](https://github.com/nano-ros-project/nano-ros/issues/6115). **Owner:** nros 241.
- Proposals to ros-launch-manifest: a link's most consecutive losses, a relay's facts, and background traffic
  on a shared medium.
- **Acceptance:** filed on ros-launch-manifest, outcome recorded here.

### W15 — The endpoint inventory

- **Tracking:** [#6173](https://github.com/nano-ros-project/nano-ros/issues/6173). Owners: the manager's assignment.
- RFC-0150 section 3.1, "S1 input: the endpoint inventory", ruled 2026-12-10. The contract declares a finite
  inventory per node instance, with `created: deferred` for endpoints created after the first spin, `count`, and
  `one_of` for a run-time choice from a finite set; unbounded names and counts are refused.
- [#6169](https://github.com/nano-ros-project/nano-ros/issues/6169) contract keys, proposed to ros-launch-manifest; [#6170](https://github.com/nano-ros-project/nano-ros/issues/6170) the build-time join in both directions,
  resolved per node instance (S1.R11 to S1.R14); [#6171](https://github.com/nano-ros-project/nano-ros/issues/6171) the run-time refusal and the first-spin seal, with
  deadline, liveliness and lifespan checked too (S1.R16, S1.R17); [#6172](https://github.com/nano-ros-project/nano-ros/issues/6172) callbacks for deferred, counted and
  one-of endpoints (S1.R15).
- **Acceptance:** an image whose contract declares endpoints builds only when the probe's rows and the inventory
  agree in both directions, and on the target every registration outside the inventory, and every missing init
  endpoint at the first spin, fails with a named error.

## Designed options and deferred work

RFC-0150 9.16 designs three options that cost an executor mechanism. None is a work item: each becomes one when
its trigger fires, and [#6156](https://github.com/nano-ros-project/nano-ros/issues/6156) tracks them with the adopted rules above.

| Option | Trigger | Where it would land |
|---|---|---|
| A: a ceiling protocol for exclusive groups | a worked example (W5) or trace (W8) where S2.R12's promotion causes a miss | the executor lock (`exec_lock.rs`) and the blocking term of `levels::response_time` |
| B: logical execution time per chain | a data-age requirement or a stated need for determinism on a safety image | per-level semantics and an output buffer released at release plus Λ; `ExecutorSemantics::LogicalExecutionTime` today only pre-samples inputs, executor-wide; a contract key via W14 |
| C: mixed criticality | a safety case needing the by-construction verdict to survive an execution time above its measured bound | C_LO and C_HI in the callback record, a mode switch reusing the executor's per-SC dispatch suppression, adaptive mixed-criticality analysis |

Offset-aware chain analysis is deferred (RFC-0150 9.17) until a worked example shows the holistic bound refusing
a chain that offsets would admit.

## Code inventory (W2, 2026-12-10)

Read on `main` at the time of writing. Paths are under `packages/core/nros-orchestration-ir/src/` unless named.

| Step | What implements it today | Matches the intended rule? | Gap |
|---|---|---|---|
| S1 callbacks and releases | `callback_record.rs`: one record per timer, subscription, service server, client response and action endpoint; release periodic / sporadic / served / unanalysable with its source; D = least `max_latency` of the paths the callback runs; C = sum of their bounds; refusal of unanalysable inputs on a safety image (`check_model`) | Mostly. The path-to-callback map is implicit (inside the D and C computation), not an output | Action endpoints always unanalysable: no release key in the grammar ([#6069](https://github.com/nano-ros-project/nano-ros/issues/6069)) |
| S2 dispatch structure | callback groups from code plus model bindings (`entry_groups.rs`, one map for all three build roads); blocking per node in `rtos_realizer.rs` (`blocking_us`, exclusive siblings) and per band in `levels.rs` (run-to-completion) | No single model of callback, group, executor, level, task and core | Two blocking terms, not composed ([#6065](https://github.com/nano-ros-project/nano-ros/issues/6065)) |
| S3 arrival models | none beyond the keys on each input | No | No propagation along topics ([#6066](https://github.com/nano-ros-project/nano-ros/issues/6066)) |
| S4 ranking to callbacks | `mapper_input.rs` is now an adapter around ros-launch-manifest's `derive`, the same derivation play_launch uses; `rtos_realizer::dense_node_ranks` and `levels::node_ranks` project the ranking per **node** | Partly: one ranking input is already shared; the projection is per node, not per callback | Callbacks of one node share one rank ([#6064](https://github.com/nano-ros-project/nano-ros/issues/6064)) |
| S5 levels and budgets | `levels.rs`: one band per rank, merged with execution times by a dynamic program over band boundaries, capped by `max_levels`, pins for authored tasks, equal priorities merged on time-slicing kernels | Yes, over node ranks | Inherits S4's node granularity |
| S6 realization | `rtos_realizer.rs`: `SchedCaps` per target; urgency, activation, deadline and budget realized as native, backfilled or degraded | Partly | No non-preemptive scope and no placement requested ([#6068](https://github.com/nano-ros-project/nano-ros/issues/6068)) |
| S7 analysis | `levels::response_time`: fixed-priority preemption-threshold response time (Wang and Saksena 1999) over the level-i busy period | Partly: used only to decide band merges | No per-callback verdict, no RTOS-side chain bound, transport not counted ([#6067](https://github.com/nano-ros-project/nano-ros/issues/6067)) |
| S8 assurance plan | only the safety-image refusal of unanalysable inputs | No | W9 |

Correction to W6's scope: replacing `mapper_input` with ros-launch-manifest's `derive` is already done (the module's own header says so); W6 keeps S4 to S6, centred on #6064.

## Acceptance for the phase

Every step S1 to S8 of RFC-0150 has its rules written, its code tied to them by rule id and its lemmas
evidenced; the analysis gives per-callback and end-to-end bounds with evidence tags; the predictions hold on
targets; and every requirement of an image has an assurance mode or is refused or reported.
