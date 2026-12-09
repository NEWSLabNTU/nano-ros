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
(section 3) are written step by step under phase-601; S1 and S2 are written (sections 3.1 and 3.2).

This RFC builds on [RFC-0108](0108-executor-preemption-levels.md) (the callback record and preemption
levels), [RFC-0079](0079-priority-is-allocated-not-authored.md) (priority is allocated) and
[RFC-0052](0052-system-model-rtos-mapper.md) (the RTOS mapper). It writes the chain they implement as one
derivation with stated rules and properties, so that each step can be verified against its code.

## 0. Scope and the three documents

The real-time work is split by what each repository owns:

| Repository | Owns | Document |
|---|---|---|
| ros-launch-manifest (rlm) | Runtime-agnostic contract design and theory: the grammar, the meaning of each key, the composition theory, the derivation of chains and the path ranking | its grammar-schema and contract-semantics design documents, in review on the [ros-launch-manifest branch docs/grammar-schema-and-semantics](https://github.com/NEWSLabNTU/ros-launch-manifest/tree/docs/grammar-schema-and-semantics/docs/design) |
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

### 3.1 S1 — From the SystemModel to paths and callbacks

**Input M0.** The resolved SystemModel and the image's execution-time profile:

- nodes N; for each node n its endpoints: publishers, subscriptions, service servers and clients, action servers and clients;
- for each node its paths P(n). Each path p has an effective trigger τ(p), one of `Timer(f, j)` (rate f, release jitter j, absent j read as 0), `Input(E)` (a set of input endpoints E), `Once`, `Aperiodic` or `Unclassified`; an optional `sync:` policy σ(p) when |E| ≥ 2; its outputs out(p); and its `max_latency` L(p) when stated;
- for each input endpoint e: its `arrival_curve.min_interarrival`, its `max_rate`, the rate of the topic it reads, and the platform file's reservation `(Q, P)` for it, each when stated; for a service server its `max_response`;
- the execution-time profile W: a bound C(p) per path boundary `"<node>/<path>"`, when the image has one.

**Output M1.** A set of callbacks K and the relation carries ⊆ K × Π, where Π is the set of all paths. Each callback κ has a node, a kind (timer, subscription, service server, service-client response, action server, action client), a release ρ(κ), a deadline D(κ) and an execution time C(κ):

```
ρ ::= Periodic(T, J) | Sporadic(Tmin) | Served(Q, P) | Inherited(R) | OneShot | Unanalysable(reason)
```

**Rules.**

```
  p ∈ P(n),  τ(p) = Timer(f, j)
 ───────────────────────────────────────────────────────  [S1.R1]
  build κ = (n, p, timer),  ρ(κ) = Periodic(1/f, j),  carries(κ, p)

  e an input endpoint of n (subscription or service server)
 ───────────────────────────────────────────────────────  [S1.R2]
  build κ = (n, e, kind(e)),  carries(κ, p) for every p ∈ P(n) with τ(p) = Input(E), e ∈ E

  κ from S1.R2,  the platform file reserves (Q, P) for e
 ───────────────────────────────────────────────────────  [S1.R3]
  ρ(κ) = Served(Q, P)

  κ from S1.R2,  no reservation,  e.min_interarrival = Tmin
 ───────────────────────────────────────────────────────  [S1.R4]
  ρ(κ) = Sporadic(Tmin)

  κ from S1.R2,  no reservation,  no Tmin,  a rate bound r (e.max_rate, else the topic's rate)
 ───────────────────────────────────────────────────────  [S1.R5]
  ρ(κ) = Sporadic(1/r)

  κ from S1.R2,  none of S1.R3 to S1.R5
 ───────────────────────────────────────────────────────  [S1.R6]
  ρ(κ) = Unanalysable("no release bound on e")       (S3 may refine it: #6066)

  k a service client of n,  I = { κ' : carries(κ', p), k ∈ out(p) }
 ───────────────────────────────────────────────────────  [S1.R7]
  build κ = (n, k, client-response),  ρ(κ) = Inherited(I)
  (its period is the least among I; Unanalysable if any member of I is, or I is empty)

  a an action server or client endpoint of n
 ───────────────────────────────────────────────────────  [S1.R8]
  build κ = (n, a, action),  ρ(κ) = Unanalysable("no release key for actions")   (#6069)

  p ∈ P(n),  τ(p) = Once
 ───────────────────────────────────────────────────────  [S1.R9]
  build κ = (n, p, once),  ρ(κ) = OneShot,  carries(κ, p)     (out of the steady-state analysis; reported)

  p ∈ P(n),  τ(p) ∈ { Aperiodic, Unclassified }
 ───────────────────────────────────────────────────────  [S1.R10]
  degrade: build κ = (n, p, external),  ρ(κ) = Unanalysable(τ(p)),  carries(κ, p)
```

**The deadline and the cost.** For every callback κ, with carried(κ) = { p : carries(κ, p) }:

```
  D(κ) = min( { L(p) : p ∈ carried(κ), L(p) stated }  ∪  { max_response(e) } )       when that set is non-empty
       = T, Tmin or P                                                                 otherwise, for Periodic, Sporadic, Served (an implicit deadline)
       = undefined                                                                    otherwise

  C(κ) = Σ_{p ∈ carried(κ)} C(p)        when C(p) is known for every p ∈ carried(κ); undefined otherwise
```

**The refusal.** On a safety image (one whose contract supervises a deadline: a path carrying `supervise:`), a callback with ρ = Unanalysable refuses the build, naming the callback and the keys that would bound it. On any other image it is reported as a degradation.

**Totality and determinism.** Every endpoint and every path matches exactly one of S1.R1, S1.R2, S1.R7, S1.R8, S1.R9 or S1.R10. Every callback from S1.R2 gets exactly one release, because S1.R3 to S1.R6 are tried in order and S1.R6 has no premise beyond the failure of the others. D and C are functions of carried(κ). So M1 is a function of M0 and W.

**Lemmas.**

- **L1.1 Coverage.** Every entity the executor can dispatch yields exactly one callback, and every path whose trigger is `Timer` or `Input` is carried by at least one callback: exactly one for a timer path and for a path with one input, one per input otherwise (RFC-0150 7.2).
- **L1.2 Release soundness.** Under assumption A2 (every input honours its contract), the releases of κ lie within ρ(κ): consecutive releases of a Periodic callback are T apart with at most J of release jitter; those of a Sporadic one at least Tmin apart; a Served one consumes at most Q per window of P.
- **L1.3 Deadline tightness.** D(κ) ≤ L(p) for every carried path p that states L(p). A callback is never given a looser deadline than any path it runs.
- **L1.4 Cost conservatism.** Under assumption A1 (every C(p) bounds the real execution time), C(κ) bounds the work of any single release of κ, because one release runs at most every carried path once.

**Evidence.** L1.1 and determinism: property tests over generated SystemModels (W4), comparing the callback set with the dispatch table the code generator emits. L1.2: the meaning of each key (ros-launch-manifest's contract semantics) plus trace properties on targets (W8). L1.3 and L1.4: immediate from the definitions; property tests check the code computes exactly these.

**Code.** `nros-orchestration-ir::callback_record` (`callback_records`, `check_model`, `unanalysable_degradations`). Today the carry relation is implicit in the D and C computation; W4 makes it an output so the lemmas can be tested directly.

### 3.2 S2 — From callbacks to the dispatch structure

**Input.** M1, the callback groups each node's code declares (with their type, mutually exclusive or reentrant, and their task binding), the model's group-to-task bindings, the authored sched tasks, and the target's capability record (`SchedCaps`).

**Output M2.** For every callback κ: its group g(κ), the group's type, its sched task t(κ) and the task's core c(κ); the exclusion relation excl ⊆ K × K; and the non-preemption relation NP, defined once S5 has assigned levels.

**Rules.**

```
  κ belongs to a group g that n's code declares for that entity
 ───────────────────────────────────────────────────────  [S2.R1]
  g(κ) = g

  κ is in no declared group
 ───────────────────────────────────────────────────────  [S2.R2]
  g(κ) = the node's default group (mutually exclusive)

  g bound to an authored sched task t (code declaration or model binding)
 ───────────────────────────────────────────────────────  [S2.R3]
  t(κ) = t                          (an authored task is a pin: S5 bands around it)

  g bound to no authored task,  the image derives its schedule
 ───────────────────────────────────────────────────────  [S2.R4]
  t(κ) = the derived task of S5

  g bound to no task,  the image does not derive
 ───────────────────────────────────────────────────────  [S2.R5]
  degrade: t(κ) = the default task,  reason "no task binding"

  t states core k,  the target supports affinity
 ───────────────────────────────────────────────────────  [S2.R6]
  c(κ) = k

  t states core k,  the target does not support affinity
 ───────────────────────────────────────────────────────  [S2.R7]
  degrade: c(κ) = the boot core,  reason "placement not realized"      (#6068)

  κ, κ' ∈ the same group g,  g mutually exclusive,  κ ≠ κ'
 ───────────────────────────────────────────────────────  [S2.R8]
  excl(κ, κ')

  κ, κ' ∈ the same group g,  g reentrant
 ───────────────────────────────────────────────────────  [S2.R9]
  excl(κ, κ')        (conservative: the executor treats every group as mutually exclusive within its task)

  level(κ') = level(κ),  c(κ') = c(κ),  κ' ≠ κ          (levels from S5)
 ───────────────────────────────────────────────────────  [S2.R10]
  NP(κ, κ')          (one worker runs a level; a started callback runs to completion)

  excl(κ, κ'),  κ' less urgent than κ
 ───────────────────────────────────────────────────────  [S2.R11]
  NP(κ, κ')          (κ cannot start while κ' holds the group)

  g mutually exclusive,  its members would map to more than one level (S5) or more than one core
 ───────────────────────────────────────────────────────  [S2.R12]
  every member of g takes one level, the most urgent rank among them, on one core;
  refuse the build where a pin (an authored task binding) splits g across levels or cores
```

S2.R10 and S2.R11 give one non-preemption relation for both causes of blocking: sharing a worker, and sharing a mutually exclusive group. Today the code computes the two separately (#6065).

S2.R12 is how exclusion is enforced. The executor does not check group exclusion when it dispatches. A group is exclusive only because its members share one level, so one worker runs them in turn. Anything that moves one member to another level breaks it silently: a per-handle scheduling-context binding (#6076), and a per-callback rank binding (#6075) if it splits a group. So the derivation keeps a group in one level or refuses the build. It never relies on a dispatch-time check that does not exist.

**Totality and determinism.** Every callback reaches exactly one of S2.R1 and S2.R2, exactly one of S2.R3 to S2.R5, and, for a task that states a core, exactly one of S2.R6 and S2.R7. excl and NP are defined by their premises alone. S2.R12 either merges a group onto one level and core, or refuses.

**Lemmas.**

- **L2.1 One home.** Every callback has exactly one group, one task and one core (the last possibly through a reported degradation).
Both lemmas below have two preconditions. **(P-group)** every mutually exclusive group lies in one level on one core (S2.R12). **(P-lock)** an executor-wide lock is held for one callback at a time, never across a whole dispatch pass. Where P-lock fails, blocking is a pass, not one callback (#6077).

- **L2.2 No hidden concurrency.** Under P-group, two callbacks run at the same time only if they are on different cores, or at different levels on one core with one preempting the other, and they are not related by excl.
- **L2.3 Single blocking.** Under P-group and P-lock, and fixed-priority preemption between levels on one core, a release of κ is blocked by at most one release of a callback κ' with NP(κ, κ') and κ' less urgent. So its blocking is at most B(κ) = max { C(κ') : NP(κ, κ'), κ' less urgent }. Under P-group, every excl pair shares a level, so the group part of NP is contained in the worker part, and the bound is preemption-threshold blocking.

**Evidence.** L2.1 and L2.2: property tests over generated group, task and core configurations (W4). L2.3: preemption-threshold scheduling (Wang and Saksena 1999) for the worker part, and the stack resource policy (Baker 1991) for the group part, which bound blocking to one lower-priority critical section; the ROS 2 executor analyses (Casini et al. 2019) for run-to-completion dispatch. W4 confirmed against the executor that exclusion holds only through the shared level, not through a dispatch-time check (#6055). That is why S2.R12 and P-group exist. W4's no-hidden-concurrency property checks that every group's members map to one level. Where P-lock fails (#6077), S7 charges a whole pass as blocking until it is fixed.

**Code.** Groups and bindings: `nros-orchestration-ir::entry_groups` (one map for the three build roads) and `CallbackGroupDecl`; tasks: `derive` and the sched task table; placement: `rtos_realizer` (`SchedCaps`); the two blocking terms today: `RealizedNode::blocking_us` and `levels::response_time`.

### 3.3 S3 to S8

Written under phase-601: S4 to S6 in W6, S7 in W7, S8 in W9. S3 (arrival propagation, #6066) follows S7.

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
