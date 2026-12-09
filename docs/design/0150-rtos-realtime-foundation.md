---
rfc: 0150
title: "The RTOS real-time foundation: a constructive derivation from ROS entities to RTOS guarantees"
status: Draft
area: runtime-api
since: 2026-12
last-reviewed: 2026-12-10
implements-tracked-by: [phase-601]
amends: []
supersedes: []
superseded-by: null
---

# RFC-0150 — The RTOS real-time foundation

**Status:** Draft (2026-12-10). The scope, goals and units (sections 0 to 2) are agreed with the user; the
transport design (section 6) is deferred; the resolutions in section 7 are proposed. The rules of each step
(section 3) are written step by step under phase-601, starting with S1 and S2.

This RFC builds on [RFC-0108](0108-executor-preemption-levels.md) (the callback record and preemption
levels), [RFC-0079](0079-priority-is-allocated-not-authored.md) (priority is allocated) and
[RFC-0052](0052-system-model-rtos-mapper.md) (the RTOS mapper). It writes the chain they implement as one
derivation with stated rules and properties, so that each step can be verified against its code.

## 0. Scope and the three documents

The real-time work is split by what each repository owns:

| Repository | Owns | Document |
|---|---|---|
| ros-launch-manifest (rlm) | Runtime-agnostic contract design and theory: the grammar, the meaning of each key, the composition theory, the derivation of chains and the path ranking | `docs/design/grammar-schema.md` and `docs/design/contract-semantics.md`, in review on the rlm branch `docs/grammar-schema-and-semantics` |
| play_launch | The Linux runtime: PREEMPT_RT, `SCHED_FIFO`/`RR`/`DEADLINE`, cgroup v2, the Linux realizer | its own foundation document |
| **nano-ros** | **The RTOS ports: Zephyr, FreeRTOS, ThreadX, NuttX, the POSIX host port, the executor, and the RTOS realizer** | **this document** |

This document takes from rlm, and does not redefine: the meaning of every contract key, the composition rules that are platform-agnostic, the chain derivation (`resolve_chains`) and the path ranking (`chain_aware_rank`). It defines what nano-ros adds: how those reach callbacks, executors, tasks and kernel constructs on an RTOS, and how each requirement is assured there.

## 1. Goals

### 1.1 What the foundation must achieve

**G1. Per-callback bounds.** For every callback with a deadline, derive an upper bound on its response time (release to completion) on the target RTOS and decide whether it meets the deadline. The bound counts the callback's own execution, interference from higher-priority work, blocking from non-preemptive work (run-to-completion dispatch, mutual exclusion, preemption thresholds), and the RMW backend's own work (its tasks, or its polling inside the executor) that shares the processor, as the backend states it (section 6).

**G2. End-to-end bounds.** For every event chain with a latency requirement, derive an upper bound by composing G1's per-callback bounds with the sampling delay at each timer boundary and the transport delay on each hop, using rlm's composition rules. Reaction time is the default meaning of a chain's `max_latency`; data age is bounded wherever a contract states it.

**G3. Reliability bounds.** For every loss or miss requirement (`drop`, `miss`: at most N in any W, no more than K consecutive), decide whether the image can meet it, deterministically and conservatively, from the per-hop and per-callback guarantees and the transport facts.

**G4. Composition rules are the core.** G1 to G3 are reached through composition rules: callback to path, path to chain, hop to chain, task to core. The platform-agnostic rules are rlm's. The rules this document adds are the RTOS ones: how kernel scheduling, executor dispatch and transport tasks enter the per-callback bound. Each rule states its assumptions and is shown sound. A rule is taken from published analysis where one exists, and proved here only where none does.

**G5. Grounded in RTOS and executor constructs.** Every parameter the analysis uses is realized by a named construct on the target, and every assumption the analysis makes is one that construct makes true:

| Analysis parameter or assumption | Kernel construct, where the target has one | nano-ros executor construct, where it does not |
|---|---|---|
| Priority order | task priority (all ports); POSIX `SCHED_FIFO` on the host port | dispatch order of one ready set per core (RFC-0108 D2) |
| Preemption between levels | one task per preemption level (RFC-0108 D3) | none above the kernel |
| Deadline order | Zephyr `k_thread_deadline_set` (EDF among equal priorities) | `SchedClass::Edf`, `BucketedEdfSet` |
| Budget per period | NuttX `SCHED_SPORADIC`; ThreadX time slice | `SchedClass::Sporadic`: charge after each dispatch, refuse until refill |
| Non-preemptive section | ThreadX preemption threshold; callback length under run-to-completion | callback length |
| Release at a known time | kernel timers | time-triggered frame around the callback |
| Starvation bound | none | a scheduled gap once a task ran too long without blocking |
| Core placement | per-task affinity (Zephyr SMP, FreeRTOS SMP, ThreadX SMP, NuttX SMP) | one executor per core (RFC-0108 D5) |
| Transport interference | transport tasks in a reserved band (RFC-0079, `above = "transport"`) | none |
| Memory determinism | static allocation, sized from the declared entities (sizing descriptor) | static pools |

`realize_rtos` already records each dimension as native, backfilled or degraded per target (`SchedCaps`). This table is that record made into the ground of the analysis. A requirement whose analysis needs a construct the target lacks is backfilled by the executor or reported as degraded. It is never assumed.

**G6. Every requirement has an assurance mode.** After derivation, each requirement is assured in at least one of three ways, and the record says which and by what:

| Mode | Meaning | nano-ros mechanisms |
|---|---|---|
| **Enforced by construction** | The analysis proves the bound, and the G5 constructs make its assumptions true. Nothing has to happen at run time | derived priorities and levels; static sizing; response time below the deadline with measured C |
| **Enforced at run time** | The bound is made to hold while the system runs by stopping or shaping the work that would break it | budget gate (`SchedClass::Sporadic`), kernel sporadic server, `deadline_policy: skip_next` / `abort`, admission of an input at its `min_interarrival` |
| **Monitored** | The bound is not guaranteed, but every violation is detected within a stated detection time and starts a stated reaction | `supervise:` with a timer or executor mechanism; `fault_reaction`; boot-time stack and arena reports |

A requirement with none of the three is a finding. On a safety image (one whose contract supervises a deadline, as RFC-0108 defines it) it refuses the build. On any other image it is reported with its reason.

### 1.2 Properties the derivation itself must have

**P1. Constructive.** Each step is a total function from one typed model to the next. Every input reaches exactly one rule, and each rule builds, degrades (builds something conservative and reports it) or refuses (names the missing fact). No silent defaults.

**P2. Facts over intent.** Requirements are taken as written. Facts (periods, timer jitter, measured execution time, transport behaviour, kernel capabilities) come from the image and the target, never from constants in the derivation. A requirement no image with those facts can meet is a finding naming the limiting fact.

**P3. Evidence-tagged verdicts.** Every verdict states what it rests on: which execution times were measured and which were missing, which constructs are native and which are backfilled, and which assumptions a degradation weakened.

**P4. Traceable.** Every requirement traces to the rules that derived its bound, the construct that realizes it, its assurance mode and its evidence. Rule ids appear in the implementing code and in the names of the tests that check them.

**P5. One derivation, every RTOS.** Everything up to the assurance plan is the same for every port. Only the realization step reads the port's capabilities.

### 1.3 Non-goals

- Linux. play_launch's document covers it. The POSIX host port is in scope only as a port with its own capability record.
- Redefining contract meanings or the platform-agnostic composition rules. Those are rlm's.
- Proving execution-time bounds (WCET). C is an input, tagged as measured, from a tool, or missing.
- Analysing the network beyond the link and transport facts the image states.

## 2. Decided structure: paths are ranked, callbacks are dispatched

The unit of causality and the unit of dispatch are different, and the derivation keeps both.

- **A path is the ranking unit.** A path is one causal step, from its trigger to its outputs. Chains are sequences of paths, so ranking per path preserves chain causality: rlm's `chain_aware_rank` drains a chain toward its sink, which only works on the causal unit. This is kept as is.
- **A callback is the dispatch unit.** The executor dispatches callbacks: one per timer, subscription, service server, client response and action endpoint. A path with a timer trigger, or with a single input, belongs to exactly one callback: the callback of its trigger. One callback may carry several paths, when one trigger feeds several outputs. A path triggered by several inputs is the case S1 must settle: with `sync:` the synchronizer's callback is the one callback; without it, each input's callback releases the path, so the path maps to several callbacks (open question 5).
- **The projection between them is explicit:** a callback's urgency is the most urgent of its paths' ranks; its deadline is the least deadline of its paths; its execution time covers all of them. This is the same rule rlm already applies from paths to a node on Linux, applied one level finer, so a callback never runs at an urgency below any path it carries.
- **Callbacks are grouped into levels and tasks** by the executor structure (section 3, S2) and RFC-0108's preemption levels.

So the chain of units is:

```
chain ─▶ path (ranked) ─▶ callback (dispatched) ─▶ callback group ─▶ executor level ─▶ RTOS task ─▶ core
```

with each arrow a rule set in section 3. Between two paths on a chain, a hop runs through the RMW backend:

```
path (publisher callback) ─▶ backend write queue ─▶ backend task or poll ─▶ link ─▶ backend read queue ─▶ path (subscriber callback)
```

whose delay and loss come from the backend's real-time profile (section 6).

## 3. The steps

| Step | From → to | Serves |
|---|---|---|
| S1 | SystemModel → paths and callbacks, each callback with its release model, and the path-to-callback map | G1, G5 |
| S2 | callbacks → dispatch structure (group, executor level, task, core) and the blocking relations | G1, G5 |
| S3 | triggers, topology and the backend profile → arrival models propagated along topics, and the delay and loss model of every hop (section 6) | G1, G2, G3 |
| S4 | rlm's path ranking and chains → callback urgency and deadline (the section 2 projection) | G1, G2 |
| S5 | → preemption levels and budgets (RFC-0108 D4) | G1, G5 |
| S6 | → realization on the port: each parameter bound to a construct, native, backfilled or degraded (`SchedCaps`) | G5 |
| S7 | → analysis: response-time bounds per callback, then rlm's chain and reliability composition | G1 to G4 |
| S8 | → assurance plan: the mode for every requirement, its mechanism and its evidence | G6 |

Each step is written in seven parts: input, output, rules, totality, properties, evidence, code.

## 4. The composition theorem

Stated in full once S7 is written. Its shape:

> If every step satisfies its lemmas, and (A1) every execution time used bounds the real one, (A2) every input honours its release model, and (A3) every construct S6 relies on is native or backfilled, then every requirement enforced by construction holds on the running image; every requirement enforced at run time holds up to the enforcement action; and every monitored requirement has each violation detected within its detection time.

Each degradation names which of A1 to A3 it weakens.

## 5. Evidence plan

- The rules in this document are normative for nano-ros.
- Each rule id appears in the implementing code (`nros-orchestration-ir`, the executor, the RTOS realizer) and in the names of its tests.
- Lemmas about the construction (totality, determinism, coverage, no hidden concurrency, the projection never lowers urgency) get property tests first. Once S1 and S2 are stable, a small Lean model proves them and runs as a test oracle against the Rust code, in a separate directory with its own CI.
- Lemmas about timing cite the published analyses they instantiate (ROS 2 executor response-time analysis, chain-aware priority, cause-effect chain latency), and Prosa where it has a mechanised version. A step is mechanised here only if a safety argument needs it.

## 6. Transport: the RMW backend as a first-class real-time component (deferred)

> **Deferred (2026-12-10, user):** the transport design below is recorded for later and is not ruled. Until it is, the RMW backend's work enters the analysis only through the reserved transport band (RFC-0079), and every verdict that a backend's tasks or hop delay could change is tagged as resting on that gap (P3).

### 6.1 Why the transport cannot stay opaque

nano-ros swaps its RMW: zenoh-pico, XRCE-DDS, Cyclone DDS and uORB today, and a backend declares itself (RFC-0071). The backend sits on every hop of every chain. What it does decides three things the goals depend on:

- **It runs work.** zenoh-pico runs its own read, lease and poll tasks; Cyclone runs receive, timed-event and housekeeping threads; XRCE runs its session from the executor's `drive_io`. That work interferes with callbacks (G1).
- **It adds delay on every hop.** Queueing in the backend, the period of the task that drains it, retransmission on a reliable stream and the link itself all add to a hop's latency (G2).
- **It decides loss.** Whether a message can be lost, and how many in a row, is a property of the backend, the QoS it was given and the link (G3).

A reserved priority band (RFC-0079) fixes where the transport tasks sit but says nothing about what they cost or what they guarantee. So the backend becomes a real-time component with stated facts, like a board.

### 6.2 Three layers

| Layer | Who states it | What it says | Where it lives |
|---|---|---|---|
| **Interface: ROS QoS** | The application, as in ROS | reliability, durability, history, depth, deadline, lifespan, liveliness, lease duration | the endpoint's QoS (and the contract's `qos:`) |
| **Requirement: contract extensions to ROS** | The integrator, in the contract | what QoS cannot say: `max_age`, `drop: { max, in, max_consecutive }`, `arrival_curve`, a link's `max_transport` | the contract (rlm owns the meaning) |
| **Fact: the backend's real-time profile** | The backend, shipped with it | what it promises for each QoS setting, what it cannot provide, the tasks it runs, and the quantities that must be measured per board | the backend descriptor (`nros-rmw.toml`) plus a reference document per backend |

The application keeps the ROS interface: the same QoS means the same thing on every backend, or the backend refuses it. The precise numbers that ROS QoS cannot express go into the contract. The backend's profile is the ground the derivation checks both against.

Part of the fact layer already exists: every backend states the QoS policies it honours (`supported_qos_policies`, a `QoSPolicyMask`), and one it does not honour is refused at endpoint creation (`IncompatibleQos`) instead of silently downgraded. The profile extends that from "which policies" to "what each policy guarantees, and at what cost".

### 6.3 The backend real-time profile

Each backend states four things.

**1. Promises per QoS setting.** For each combination the backend supports, what it guarantees. For example:

| QoS | Promise (illustrative; each backend states its own) |
|---|---|
| reliable, keep-last N | no loss while the link delivers within the retransmission window and the reader keeps up; under overflow the oldest is overwritten; delivery in order |
| reliable, keep-all | no loss while buffers last; the writer blocks or fails when they do (which one is stated) |
| best effort | no retransmission; loss is whatever the link loses |
| deadline D | the backend detects a missed deadline within D + its detection delay, or states that it cannot |
| liveliness with lease L | loss of the peer is detected within L + its detection delay |

**2. What it cannot provide.** An explicit list, because an absence is a fact the derivation needs: for example "no bound on retransmission latency", "deadline not detected; delegated to the executor monitor", "ordering not kept across two publishers", "no admission control on a subscriber".

**3. The tasks it runs.** Each with its release model, its placement and its cost:

| Field | Meaning |
|---|---|
| name | `zenoh.read`, `zenoh.lease`, `cyclone.recv`, … |
| release | periodic (period), sporadic (per datagram, bounded by the link's packet rate), or executor-polled (runs inside `drive_io`) |
| placement | the reserved transport band, a priority within it, or the executor |
| cost | C per release, measured per board (a fact the image supplies, like the callbacks' C) |
| blocking | locks shared with callbacks (the session lock), and their longest hold |

An executor-polled backend has no task of its own; its work becomes an `io` pseudo-callback in the executor, with the release of the spin loop and the cost of `drive_io`.

**4. The per-hop delay model.** How a message's delay through the backend is built from the facts above: the writer-side queue, the draining task's period or poll, retransmission rounds on a reliable stream, the link's delay (`links.<n>` facts), and the reader-side queue. The model is a formula over facts, not a number, so the same backend gives different bounds on different boards and links.

### 6.4 How the derivation uses it

- **G1:** the backend's tasks enter the response-time analysis as real tasks, with their release and cost, at their placement. An executor-polled backend enters as the `io` pseudo-callback. Shared locks enter as blocking terms.
- **G2:** each hop's delay is the backend's delay model evaluated with the image's facts, added to the chain by rlm's composition rules.
- **G3:** a `drop` requirement on a topic is checked against the backend's promise for that topic's QoS and the link's loss facts. Reliable with a bounded retransmission window over a link within its stated loss: the requirement can be enforced by construction. Best effort: monitored at most, and a deterministic `drop` bound over a lossy link is a feasibility finding naming the link.
- **QoS honesty:** a requirement whose QoS the backend refuses never reaches analysis, because the endpoint is refused at creation.
- **Assurance (G6):** the profile says which mode each transport-borne requirement can have on that backend. A deadline QoS the backend detects is monitored by the backend; one it cannot detect falls to the executor monitor; one neither can detect has no mode and is a finding.

### 6.5 Options considered

| Option | Cost | What it misses |
|---|---|---|
| Reserved band only (today) | none | interference, hop delay and loss are all unmodelled |
| Band plus a utilization bound | one number per backend | hop delay and loss; a utilization bound does not bound response time without the release model |
| Transport as a blocking term only | small | correct only for executor-polled backends; wrong for backends with their own tasks |
| **Backend real-time profile (proposed)** | a descriptor section and a reference document per backend; per-board measurement of task cost | nothing structural; precision depends on how well each backend states its delay model |

The proposal is the profile. It is also how the user's requirement on swappable RMWs is met: switching the backend changes the facts, the derivation re-checks every requirement against the new facts, and a requirement the new backend cannot assure is reported, not silently weakened.

## 7. Proposed resolutions of the other open questions

### 7.1 One callback carrying paths of two chains

**Options.** (a) The callback takes the most urgent path's rank, its deadline is the least among its paths, and the two chains are reported as coupled. (b) Split the callback. (c) Let the author choose which chain wins.

**Proposed: (a).** A ROS callback cannot be split (b), and an authored choice (c) is a second copy of facts the ranking already has. Correctness does not depend on which chain "wins": each chain's analysis uses the callback's actual response time at its actual level, so both chains get sound bounds. What the projection decides is only optimality. The coupling is reported so an author can see that two chains share a callback and therefore interfere.

### 7.2 A path with several inputs and no `sync:`

**Options.** (i) One path, released by each of its inputs' callbacks. (ii) Split into one path per input.

**Proposed: (i).** The path is the contract's causal unit and the unit rlm ranks; splitting it (ii) would create paths the author never wrote. Under (i): the path maps to every input's callback; each of those callbacks carries the path and takes its rank by the projection; the path's release model is the sum of its inputs' arrival models; and in a chain, only the callback of the input on the chain's route is on the chain, while the others are interference. This keeps S1 total: every path maps to one or more callbacks, and every callback carries one or more paths.

### 7.3 Assurance modes per integrity level

**Options.** (a) A fixed table in nano-ros. (b) A safety profile states it as data. (c) No rule; report only.

**Proposed: (b), with a default.** Integrity levels (ASIL, SIL, DAL) are already contract vocabulary, and profiles of the safety standards are rlm extensions. A profile states, per integrity level, which assurance modes are acceptable: for example, at the highest levels a requirement must be enforced by construction and also monitored; at the lowest, monitoring alone is acceptable. nano-ros enforces what the profile states and owns none of the policy. With no profile, the default is RFC-0108's rule: on a safety image every requirement needs at least one mode, and elsewhere a requirement with none is reported.

### 7.4 Where the documents land

**Proposed:**
- This document becomes a nano-ros RFC, with a phase doc tracking S1 to S8 and the evidence plan, per the repository's convention that every RFC lands with a phase doc.
- The backend real-time profile (section 6) is an amendment to RFC-0071: a `[realtime]` section in `nros-rmw.toml` (promises, cannot-provide, tasks, delay model), plus one reference document per backend that lists its promises and limits in prose, measured on the boards it supports.
- Contract extensions needed by section 6, if any are missing (for example a transport-delay requirement per topic), are proposals to rlm, not keys nano-ros invents.

## 8. Still open

1. The exact `[realtime]` schema in `nros-rmw.toml`, and how a backend's delay model is written so the derivation can evaluate it (a small expression over named facts, or one of a fixed set of shapes).
2. Which contract key states a per-topic transport-delay requirement, if `links.<n>.max_transport` is not enough. That is a proposal to rlm.
3. How task costs for the backend are measured and recorded per board, alongside the callbacks' C (the same `[wcet]` profile, or the backend's own).
