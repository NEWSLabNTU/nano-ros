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
transport design (section 6) is ruled in its three central points and proposed in the rest; the resolutions in
section 7 are proposed. The rules of S1 to S8 are written (section 3).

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

**G1. Per-callback bounds.** For every callback with a deadline, derive an upper bound on its response time (release to completion) on the target RTOS and decide whether it meets the deadline. The bound counts the callback's own execution, interference from higher-priority work, blocking from non-preemptive work (run-to-completion dispatch, mutual exclusion, preemption thresholds), and the RMW backend's own work (its tasks, or its polling inside the executor) that shares the processor, as its transport profile states it (section 6).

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

whose delay and loss come from the realization of that hop: the RMW's and the link's components on this board (section 6).

## 3. The steps

| Step | From → to | Serves |
|---|---|---|
| S1 | SystemModel → paths and callbacks, each callback with its release model, and the path-to-callback map | G1, G5 |
| S2 | callbacks → dispatch structure (group, executor level, task, core) and the blocking relations | G1, G5 |
| S3 | triggers, topology and the hop realizations (section 6) → arrival models propagated along topics, and the delay and loss model of every hop (section 6) | G1, G2, G3 |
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
Both lemmas below have two preconditions. **(P-group)** every mutually exclusive group lies in one level on one core (S2.R12). **(P-lock)** an executor-wide lock is held for one callback at a time, never across a whole dispatch pass. Where P-lock fails, blocking is a pass, not one callback (#6077). W4 confirmed that every shipped runner (the FreeRTOS, NuttX and Zephyr runners and the Rust levels) sets the thread identity, and every multi-thread path holds the lock per callback, so P-lock holds for shipped images; #6077 applies only to a runner outside the tree.

- **L2.2 No hidden concurrency.** Under P-group, two callbacks run at the same time only if they are on different cores, or at different levels on one core with one preempting the other, and they are not related by excl.
- **L2.3 Single blocking.** Under P-group and P-lock, and fixed-priority preemption between levels on one core, a release of κ is blocked by at most one release of a callback κ' with NP(κ, κ') and κ' less urgent. So its blocking is at most B(κ) = max { C(κ') : NP(κ, κ'), κ' less urgent }. Under P-group, every excl pair shares a level, so the group part of NP is contained in the worker part, and the bound is preemption-threshold blocking.

**Evidence.** L2.1 and L2.2: property tests over generated group, task and core configurations (W4). L2.3: preemption-threshold scheduling (Wang and Saksena 1999) for the worker part, and the stack resource policy (Baker 1991) for the group part, which bound blocking to one lower-priority critical section; the ROS 2 executor analyses (Casini et al. 2019) for run-to-completion dispatch. W4 confirmed against the executor that exclusion holds only through the shared level, not through a dispatch-time check (#6055). That is why S2.R12 and P-group exist. W4's no-hidden-concurrency property checks that every group's members map to one level. Where P-lock fails (#6077), S7 charges a whole pass as blocking until it is fixed.

**Code.** Groups and bindings: `nros-orchestration-ir::entry_groups` (one map for the three build roads) and `CallbackGroupDecl`; tasks: `derive` and the sched task table; placement: `rtos_realizer` (`SchedCaps`); the two blocking terms today: `RealizedNode::blocking_us` and `levels::response_time`.

### 3.3 S3 — Arrival models along topics, and the hop model

**Input.** M1. The topic graph: for every topic, its publishers (output endpoints named in `out(p)` of some path) and subscribers (S1.R2 callbacks). The QoS of each endpoint (history, depth, reliability). For each hop (publisher endpoint to subscriber endpoint), its realization (section 6): the chain of components the RMW and the link run, each with its delay interval and loss. Until an RMW and its link have profiles, the link's `max_transport` when the contract states one. The response-time bounds R(κ), and the best-case bounds Rmin(κ) (0 when unknown), from S7.

**Output M3.** For every subscription callback κ, an arrival model: an arrival curve η_κ(Δ), the largest number of releases in any window of length Δ, written as a period and a jitter, η(Δ) = ⌈(Δ + J)/T⌉. For every hop h, a delay interval [δmin(h), δmax(h)] (or "unbounded"), and a loss condition.

**Rules.**

```
  o an output endpoint,  P(o) = { κ : carries(κ, p), o ∈ out(p) }
 ───────────────────────────────────────────────────────  [S3.R1]
  the publications on o are bounded by Σ_{κ ∈ P(o)} η_κ^out,   where
  η_κ^out has κ's period and the output jitter J + R(κ) − Rmin(κ)        (one publication per release per path)

  topic t with publishers o1 … om inside the image
 ───────────────────────────────────────────────────────  [S3.R2]
  η_t = Σ_i η_{o_i}                                                       (superposition)

  κ subscribes to t over hop h,  δmax(h) bounded
 ───────────────────────────────────────────────────────  [S3.R3]
  η_κ(Δ) = η_t(Δ + δmax(h) − δmin(h))                                    (the hop adds its delay variation as jitter)

  κ subscribes to t,  t has no publisher in the image
 ───────────────────────────────────────────────────────  [S3.R4]
  η_κ from the input's own keys (S1.R3 to S1.R6)                          (an external input: only the contract bounds it)

  κ has both a propagated η_κ and a stated min_interarrival,  they disagree
 ───────────────────────────────────────────────────────  [S3.R5]
  use the propagated model;  report the stated key as a finding          (P2: the stated key is a fact the image contradicts)

  any hop on the route into κ has δmax unbounded
 ───────────────────────────────────────────────────────  [S3.R6]
  degrade: η_κ from S3.R4's keys if stated, else Unanalysable;  tag "transport delay unbounded"

  κ reads t with KEEP_LAST(d)
 ───────────────────────────────────────────────────────  [S3.R7]
  no queue-overwrite loss iff η_κ(R(κ)) ≤ d                               (at most d samples arrive while one is being served)
```

S3.R1 refines S1's release of a subscription callback when the contract states no key on it (#6066): the subscriber of a 10 Hz timer path is sporadic with T = 100 ms and the publisher's response-time jitter, not unanalysable.

**S3 and S7 form one fixed point.** S3.R1 needs R from S7, and S7 needs η from S3: the jitter of an output depends on the response time of the callback that produces it. This is holistic analysis (Tindell and Clark 1994). Iterate: start with every output jitter at the publisher's own release jitter, compute S7, recompute S3, repeat. Every term is monotone non-decreasing in the jitters, so the iteration converges to the least fixed point or passes a bound. The bound is a callback whose R exceeds its D, or whose jitter exceeds a stated horizon; then the iteration stops, the affected callbacks get the verdict "misses" (S7.R2), and nothing downstream of them is reported as meeting.

**Totality.** Every subscription callback reaches exactly one of S3.R3, S3.R4 or S3.R6. S3.R5 and S3.R7 add findings and loss conditions and never remove a model.

**Lemmas.**
- **L3.1 Arrival soundness.** Under A1 (C bounds the real execution time) and A2 (every external input honours its keys), and with every δ a true bound, the releases of every subscription callback in any window of length Δ are at most η_κ(Δ).
- **L3.2 The fixed point is sound.** The least fixed point of S3 and S7 upper-bounds every response time and jitter; stopping early at the bound refuses or degrades, and never reports a bound that was not reached.
- **L3.3 Overwrite loss.** Under L3.1, a KEEP_LAST(d) queue on a callback that meets S3.R7 never overwrites an unread sample.

**Evidence.** L3.1 and L3.2: holistic analysis (Tindell and Clark 1994) and arrival curves from real-time calculus (Thiele, Chakraborty and Naedele 2000). L3.3 is direct from L3.1. Property tests over generated topic graphs, including cycles (W4). Golden examples with a publisher, a subscriber and a hop, computed by hand (W5).

**Code.** None yet. The subscriber release is in `callback_record` (S1.R2 to S1.R6). A new `arrival` module in `nros-orchestration-ir` holds S3 and its fixed point with S7.

### 3.4 S4 — From the path ranking to callback urgency

**Input.** M1 (the callbacks K, the carries relation, D(κ) and C(κ)), the issuers of every client response (the paths p with k ∈ out(p), S1.R7), and rlm's `RankedPlan`: items `(node, path, fine_group)` most urgent first, the items of one tie group sharing a fine group. A path is *ranked* when it appears in the plan; `Once`, `Aperiodic` and `Unclassified` paths, and `Input` paths with no `max_latency`, do not. For a ranked path p, r(p) is the position of its most urgent item's fine group in plan order (a path on several chains has several items).

**Output M4.** For every callback κ its urgency u(κ), a dense rank with 0 the most urgent, and the rule that gave it (path, local or background). For every node n its runtime-bound rank ub(n). S4 does not change D(κ): S1 already takes the least deadline of the carried paths, which is the projection section 2 asks for.

**Rules.**

```
  R(κ) = { r(p) : p ranked,  carries(κ, p)  or  (κ a client response and p issues it) } ≠ ∅
 ───────────────────────────────────────────────────────  [S4.R1]
  u₀(κ) = min R(κ)                                (the most urgent path it runs or answers)

  R(κ) = ∅,  D(κ) stated (a path's max_latency or a server's max_response)
 ───────────────────────────────────────────────────────  [S4.R2]
  u₀(κ) = the position rlm's non-chain order gives a path of κ's node criticality and budget D(κ):
          equal (criticality, budget) to a non-chain group joins its rank; otherwise just before the
          first non-chain group it sorts ahead of, or after the last;   tag "ranked locally"

  none of S4.R1, S4.R2
 ───────────────────────────────────────────────────────  [S4.R3]
  degrade: u₀(κ) = ⊥ (background),  reason "no ranked path and no stated deadline"

  the defined u₀ values in order, renumbered 0, 1, 2, … (equal values one number);  ⊥ ↦ the next number
 ───────────────────────────────────────────────────────  [S4.R4]
  u(κ) = that number

  n a node,  U(n) = { u(κ) : κ of n,  not background } ≠ ∅
 ───────────────────────────────────────────────────────  [S4.R5]
  ub(n) = min U(n), renumbered densely across nodes;   every κ of n runs at ub(n)
  (until the runtime binds a rank per callback, #6075.  A node with U(n) = ∅ has no ub and no derived task:
   its callbacks run on the default task, below every derived level (S2.R5), so L2.1 still holds)
```

S4.R2 exists because rlm ranks no path that states only a server's `max_response`. It applies rlm's own non-chain rule (criticality, then budget, the deadline-monotonic order extended over timers and inputs), so the local rank and rlm's agree on everything rlm does rank. It is retired when rlm ranks service paths, and S4.R1 then covers the case. An implicit deadline (T, Tmin or P) does not reach S4.R2: rlm leaves an input path without a stated latency unranked on purpose, and S4 does not overrule it.

A OneOf callback (S1.R15) carries the paths of every member, so S4.R1 gives it the most urgent of them: the urgency whichever member the code chooses could need. That is the worst-member rule S1 applies to its release and cost, applied to urgency.

A background callback (S4.R3) keeps the implicit deadline S1 gave it (T, Tmin or P). No requirement is stated, so a miss of it refuses nothing; but S7 still reports it, because that is where S3.R7's keep-last queue starts to overwrite samples.

S4.R5 is what S5 and S7 use while the runtime binds one rank per node. Analysing a callback at u(κ) when the executor dispatches it at ub(n) would under-count the interference the node's other callbacks suffer from it, so until the per-callback binding lands, the levels, the priorities and the analysis all read ub. Chain apportionment (splitting a chain's `max_latency` into callback deadlines) is out of scope: S7 checks chains end to end.

**Totality and determinism.** Every callback meets exactly one of S4.R1 to S4.R3, tried in order. S4.R4 and S4.R5 are functions of the multisets they renumber. So M4 is a function of M1 and the `RankedPlan`, and rlm's ranking is deterministic.

**Lemmas.**

- **L4.1 No callback below its paths.** For every ranked p with carries(κ, p), u(κ) is at least as urgent as the dense number of r(p). The projection never lowers urgency.
- **L4.2 Order is kept.** Between two callbacks ranked by S4.R1, u orders them exactly as their most urgent paths are ordered, equal ranks included.
- **L4.3 Refines the node rank.** When no callback is ranked locally, ub(n) equals the dense node rank the plan alone gives (the least rank of the node's items). So binding a node at its most urgent callback changes no node's urgency, and the change is that each callback now has its own u, which #6064 asks for.
- **L4.4 Dense.** The defined values of u are {0, …, k − 1}, and so are the values of ub. A gap would spend an address of the application pool on no level.
- **L4.5 The lift keeps the order.** Allocating priorities from ub and then lifting the sched tasks that name the transport band (RFC-0079 section 6) never inverts two nodes on the same side of the lift: ub(n) < ub(n') implies prio(n) is at least as urgent as prio(n'), on every port and when the pool compresses. The ranks the executor is seeded with, taken after the lift, keep the same order.

**Evidence.** L4.1, L4.2 and L4.4: seeded property tests over generated models with timers, multi-path subscriptions and deadline-only servers, checked against an independent computation of r(p). L4.3: a property test against the plan-only node ranks. L4.5: a property test over four ports with random lift sets. Unit tests for #6064 (two callbacks of one node at different u), for S4.R2 before, between, tied with and after the timers, for a client response ranked by its issuer (and not by the issuer's other paths), and for background. Each test was checked by a mutation that it catches.

**Code.** `nros-orchestration-ir::callback_rank`: `callback_ranks` (S4.R1 to S4.R4), `runtime_bound_ranks` (S4.R5) and `plan_node_ranks` (S4.R5 over the plan alone), reading S1's M1 (`carried`, and `inherited_from` for a client response's issuers). `rtos_realizer::realize_rtos_ranked` allocates from ub; `DerivedSchedule::callback_ranks` holds M4.

### 3.5 S5 — Preemption levels and budgets

**Input.** M2 (groups, tasks, cores, excl, NP), M4 (u, ub), C(κ), ρ(κ) and D(κ) from S1, the level cap `max_levels` (the image's own, from its priority plan, else the platform default of RFC-0108 D4), and whether the kernel time-slices equal priorities.

**Output M5.** Per core, the levels Λ. Each level λ has its members, its most urgent rank top(λ), its least urgent rank bot(λ), its kernel priority prio(λ) and its threshold thr(λ). The level of every callback. The budget request of every callback, β(κ) ∈ { Reserve(Q, P), Enforce(C), None }.

**Rules.** They restate RFC-0108 D4 rules 1 to 8 over callbacks instead of nodes, and the code keeps each D4 number in its comments. Until S4.R5 is retired, "the rank of κ" below is ub of κ's node.

```
  a mutually exclusive group g (S2.R12)
 ───────────────────────────────────────────────────────  [S5.R1]
  g enters the banding as one unit, at the rank of its most urgent member      (before any band is chosen)

  the derived analysable callbacks on core c (S2.R4),  groups as units (S5.R1)
 ───────────────────────────────────────────────────────  [S5.R2]   (D4 rule 1)
  start: one band per distinct rank

  no pin on c,  every callback in c's analysable bands has C and D,  no floating interference
 ───────────────────────────────────────────────────────  [S5.R3]   (D4 rule 2)
  bands = the fewest contiguous bands in which every member meets its S7.R1 bound R(κ) ≤ D(κ)
          (ties: the largest least slack (D − R) / D);  none feasible ⇒ S5.R12

  |bands| > max_levels
 ───────────────────────────────────────────────────────  [S5.R4]   (D4 rule 3)
  merge the least urgent adjacent pair whose more urgent band is unprotected
  (protected: a member states a deadline or runs a supervised path);  none unprotected ⇒ a forced merge, reported;
  the level of S5.R8 is never in a pair, unless the cap leaves no other merge:
  then the analysable members merged into it lose their verdicts, and the report names them

  an authored task t on c (S2.R3)
 ───────────────────────────────────────────────────────  [S5.R5]   (D4 rules 4 and 6)
  t is a level of its own at its authored priority;  no derived band spans it

  the kernel time-slices equal priorities,  two levels map to one kernel priority
 ───────────────────────────────────────────────────────  [S5.R6]   (D4 rule 8)
  merge them

  κ ∈ λ,  its rank ≠ top(λ)
 ───────────────────────────────────────────────────────  [S5.R7]   (D4 rule 5)
  report: κ dispatched at top(λ)'s priority, ordered inside λ by the executor

  ρ(κ) = Unanalysable,  derived
 ───────────────────────────────────────────────────────  [S5.R8]
  κ goes to one level of the unanalysable callbacks on its core, below every analysable level:
  there it only receives interference, and no analysable member is blocked by its unknown C

  every level λ
 ───────────────────────────────────────────────────────  [S5.R9]
  prio(λ) = the kernel priority allocated to top(λ) (RFC-0079),  thr(λ) = top(λ)

  S7 reports a miss with the chain-aware level order
 ───────────────────────────────────────────────────────  [S5.R12]
  order the levels by Audsley's assignment, lowest priority first:
    (the level of S5.R8 stays at the bottom and is not searched)
    at each position, among the unplaced levels whose members all meet their deadlines
    with every other unplaced level above them, place the one the chain-aware order ranks least urgent;
  if some position has no candidate, the set is unschedulable for these levels: S7's misses stand

  ρ(κ) = Served(Q, P)
 ───────────────────────────────────────────────────────  [S5.R13]
  β(κ) = Reserve(Q, P)

  ρ(κ) ∈ { Periodic, Sporadic },  C(κ) defined,  κ protected
 ───────────────────────────────────────────────────────  [S5.R14]
  β(κ) = Enforce(C(κ))                (an overrun of C is detectable per release; S8 picks enforce or monitor)

  otherwise
 ───────────────────────────────────────────────────────  [S5.R15]
  β(κ) = None
```

S5.R10 and S5.R11 are not used: the ids keep S5.R12's number, which section 9.15 adopted and other documents cite. S5.R12 is optimal for the given level membership, and it reproduces the chain-aware order whenever that order is feasible (section 9.15). When it reorders, S5.R3 to S5.R6 run once more on the new order; merging only removes levels, so the result stays feasible.

S5.R1 comes first because a promotion after banding would add interference to bands S5.R3 already proved. While S4.R5 binds per node, a group sits inside one node and the rule changes nothing; it matters once the runtime binds a rank per callback.

The blocking S5.R3 charges is S2's single term, B(κ) = max { C(κ') : NP(κ, κ'), κ' less urgent }, for both causes (a shared worker and a shared group), in place of the two terms the code keeps today (#6065). Before it starts, κ suffers interference from every callback on its core of equal or more urgent rank; once it runs, only from levels more urgent than thr(λ).

**Totality and determinism.** S5.R1 and S5.R2 always apply. S5.R3 to S5.R6 apply once each, in order, and each is a function of the bands it is given; S5.R12 runs only on a miss, and is deterministic because it breaks ties by the chain-aware order. Every callback reaches exactly one of S5.R13 to S5.R15. So M5 is a function of M2, M4, C and the platform facts.

**Lemmas.**

- **L5.1 Order is kept.** If κ is more urgent than κ' on one core, its level is at least as urgent as the level of κ'.
- **L5.2 The cap.** A core runs at most max_levels derived levels, unless only a merge of a protected band would meet the cap; that merge is reported.
- **L5.3 The analysed merge is sound.** When S5.R3 applies, every analysable member meets its deadline under A1 and A2 and the provisos of L2.3. No unanalysable callback shares its level (S5.R8, kept apart by S5.R4 and S5.R12), so no member's blocking includes an unknown C; a member the cap forces into that level has no verdict.
- **L5.4 One budget meaning.** β is the only per-callback budget. The report about the level count is named `level-cap`, not `level-budget`, and the node-level `budget_us` (the largest path cost) and `blocking_us` (the longest sibling) are retired in favour of β(κ) and B(κ). `blocking_us` retires with S5's code. `budget_us` is also the runtime's budget today: it is lowered into each sched task's Sporadic context. So it stays, read by no analysis, until S8 lowers β(κ) to the runtime, and retires then.

**Evidence.** L5.1 and L5.2: property tests over generated configurations. L5.3: the existing exact-value test of the analysed merge, and a property test that every band S5.R3 returns passes the S7.R1 bound. The analysis is Wang and Saksena (1999); S5.R12 is Audsley's assignment (Audsley 2001; Davis and Burns 2011), section 9.15.

**Code.** `levels::derive_levels` (D4 rules 1 to 8, banding today by node; per callback once S4.R5 is retired), `levels::response_time` (B from NP), `derive::level_sched_task`. The rename to `level-cap` and the retirement of `budget_us` and `blocking_us` land with S5's code; until then those names are what the code reports.

### 3.6 S6 — Realization on the port

**Input.** M5 and the target's capability record `SchedCaps` (`edf`, `reservation`, `preempt_threshold`, `affinity`, `n_cores`, `n_priorities`, `low_number_is_high`).

**Output M6.** For every level λ and every dimension d ∈ { urgency, activation, deadline, budget, non_preempt_scope, placement }, one outcome:

```
o ::= Native(construct) | Backfill(mechanism) | Degrade(reason) | NotRequested
```

**Rules.**

```
  no other level on λ's core has prio(λ)
 ───────────────────────────────────────────────────────  [S6.R1]  urgency
  Native(kernel priority)
  — another level on λ's core has prio(λ) (a Compressed allocation, or fewer kernel priorities than levels):
    Degrade("levels share a kernel priority");   allocation Refused: no derived task (the pool is empty)

  λ's members are timer callbacks
 ───────────────────────────────────────────────────────  [S6.R2]  activation
  Native(kernel or executor timer)
  — a Sporadic member: Degrade("minimum inter-arrival monitored, not enforced")

  a member of λ has D
 ───────────────────────────────────────────────────────  [S6.R3]  deadline
  λ asks for no deadline order inside itself:   Native(fixed priority, checked by S7)      (section 9.4)
  λ asks for deadline order (S7.R3),  caps.edf:  Native(EDF)
  λ asks for deadline order,  ¬caps.edf:         Degrade("deadline order not realized")
  no member has D:                               NotRequested

  a member has β = Reserve(Q, P)
 ───────────────────────────────────────────────────────  [S6.R4]  budget
  caps.reservation: Native(kernel reservation, analysed as (Q, P) by S7.R2);
  ¬caps.reservation: Backfill(executor budget accounting, analysed by S7.R2b: (Q, P) plus one carried-in job)
  — β = Enforce(C) only: Backfill(per-release overrun check);   every β = None: NotRequested

  λ has two or more members (S2.R10)
 ───────────────────────────────────────────────────────  [S6.R5]  non_preempt_scope (worker)
  Native(one worker per level: a started callback runs to completion)
  (on every port by construction;  caps.preempt_threshold also allows prio(λ) at bot(λ) with threshold thr(λ),
   which saves kernel priorities and changes no bound)

  κ, κ' ∈ λ with excl(κ, κ') (S2.R8, S2.R9)
 ───────────────────────────────────────────────────────  [S6.R6]  non_preempt_scope (group)
  Native(the shared level, S2.R12) when P-group and P-lock hold;
  else Degrade("group exclusion not kept: blocking is a pass")

  λ's task states core k (S2.R6, S2.R7),  or the derivation places λ (S2.R13)
 ───────────────────────────────────────────────────────  [S6.R7]  placement
  caps.affinity,  n_cores known,  k < n_cores:   Native(affinity mask)
  caps.affinity,  n_cores unknown:               Degrade("core count unknown")
  ¬caps.affinity:                                Degrade("placement not realized"),  c = the boot core
  no core stated and nothing placed:             NotRequested
  (S7 analyses the REALIZED core: under a Degrade, every level of the image on the boot core)

  a safety image,  κ protected,  κ' on κ's core,  o(level(κ'), d) = Degrade for d ∈ { urgency, deadline, budget }
 ───────────────────────────────────────────────────────  [S6.R8]
  refuse the build, naming the level, d and the reason;   on any other core, or any other image: report it
```

S6.R8's scope is the core: a degraded urgency, deadline or budget on a level that shares a core with a protected callback changes the interference that callback's bound counts, so the bound S7 reports would rest on a construct that does not exist. A degradation on another core changes no bound S7 computes, and is reported. S6.R2's sporadic degradation is monitored, not refused: an arrival faster than Tmin breaks assumption A2, which S8 supervises.

**Totality and determinism.** For each level and each dimension exactly one outcome, chosen by `SchedCaps` fields and M5 facts alone.

**Lemmas.**

- **L6.1 Every request is answered.** No dimension of any level is left without an outcome. Today `non_preempt_scope` has no field and placement is NotRequested on every build; #6068 is the absence of S6.R5 to S6.R7.
- **L6.2 A3 is checkable.** The composition theorem's A3 holds exactly when M6 has no Degrade, on a dimension S7 uses, for a level on the core of a protected callback, where the core is the one the level is realized on. S6.R8 turns that into a build-time refusal on safety images. A deadline met by fixed priority and checked by S7 is Native (S6.R3), so a non-EDF port refuses nothing on its account.
- **L6.3 One ranking, many ports.** For two targets M5 differs only through max_levels and time slicing, and M6 carries the rest. The existing test that one ranking realizes differently per platform is the seed.

**Evidence.** A table test of M6 over every port's `SchedCaps` row and every dimension. Trace properties on targets (W8) for Native EDF, Native affinity and run-to-completion per level.

**Code.** `rtos_realizer` (`SchedCaps`, `DimRealization`; its `Backfill` is this section's Backfill). Today an outcome exists only for deadline, budget and placement, per node; S6's code makes the dimension a type with one outcome per level, reads `n_cores` from the board descriptor (it is `None` on every road today), and passes the WCET profile to production placement. Analysis-gated placement (S2.R13, #6153) lands with it.

### 3.7 S7 — Response-time analysis and composition

**Input.** M2 (groups, tasks, cores, NP), M3 (arrival models and hop delays), M5 (levels, priorities, thresholds, budgets), M6 (realization outcomes), C(κ) and D(κ). The RMW backend's own work: its tasks with their cost and period, or its polling cost per executor pass (the demands of its components, section 6.3; a gap until the RMW has a profile). The kernel overhead per release (tick, context switch), from the board's facts when stated.

**Output M7.** For every callback with a deadline, a verdict: Meets(R), Misses(R) or Unanalysable(reason). For every chain with a latency requirement, a bound or the reason there is none. For every loss or miss requirement, a decision. Every verdict carries its evidence tag (P3).

**The scheduling model.** Callbacks are partitioned onto cores (S2), and each core is analysed alone. On one core, levels are scheduled by fixed priority with preemption between levels; inside a level, one worker runs callbacks to completion. That is fixed-priority scheduling with preemption thresholds (Wang and Saksena 1999): a callback runs at its level's priority, and once started it can be preempted only by a more urgent level.

**Rules.**

```
  κ on core c,  ρ(κ) analysable,  C(κ), D(κ) defined,  its level FIFO or fixed-priority,  P-group and P-lock hold
 ───────────────────────────────────────────────────────  [S7.R1]
  R(κ) = the worst response over every job of κ's level-i busy period, with:
         B(κ)    = max { C(κ') : NP(κ, κ'), κ' less urgent }               (S2 L2.3)
         I_hp(t) = Σ_{κ' at a more urgent level on c} η_κ'(t) · C(κ')        (interference before start and after)
         I_eq    = the jobs of equal or more urgent rank released before κ's job starts   (run to completion)
         I_tr(t) = Σ_{backend task above κ's level} η_tr(t) · C_tr          (section 6.3; a gap until stated)
         I_os(t) = the kernel overhead per release, for every release counted above
  examining every job of the busy period, not only the first                (non-preemptive work is not sustainable otherwise)

  κ served alone by a server:  ρ(κ) = Served(Q, P),  realized (S6 Native or Backfill)
 ───────────────────────────────────────────────────────  [S7.R2]
  R(κ) = 2(P − Q) + ⌈C(κ)/Q⌉ · P                                            (the server's worst supply delay plus its service)
  and, to every other callback, κ is the periodic task (Q, P)

  κ at a level dispatched by EDF (Native or Backfill deadline order)
 ───────────────────────────────────────────────────────  [S7.R3]
  R(κ) by non-preemptive EDF analysis of the level, inside the supply the more urgent levels leave;
  until implemented: Unanalysable("EDF level analysis not implemented")    (a FIFO bound is not sound under EDF)

  R(κ) computed
 ───────────────────────────────────────────────────────  [S7.R4]
  Meets(R) if R ≤ D(κ),  Misses(R) otherwise

  ρ(κ) Unanalysable,  or C(κ) undefined,  or P-lock fails without a bound on a pass
 ───────────────────────────────────────────────────────  [S7.R5]
  Unanalysable(the missing fact)                                           (never a bound from an absent number)

  a chain ⟨p1 … pn⟩ with a latency requirement
 ───────────────────────────────────────────────────────  [S7.R6]
  give rlm's chain composition, per step:  R of the callback that runs p_i,  δmax of the hop into p_{i+1},
  and for a timer-triggered p_{i+1} its period and release jitter (the sampling delay);
  rlm composes reaction time, and data age where the contract states it

  any step of the chain has no R or no δ
 ───────────────────────────────────────────────────────  [S7.R7]
  the chain is unbounded,  naming the step and the missing fact

  a miss requirement (at most m in any K) on κ
 ───────────────────────────────────────────────────────  [S7.R8]
  Meets(R) ⇒ 0 misses: the requirement holds;
  Misses(R) ⇒ not shown here; S8 looks for run-time enforcement (deadline_policy) or monitoring

  a drop requirement on a subscription κ
 ───────────────────────────────────────────────────────  [S7.R9]
  holds by construction iff S3.R7 holds for κ and the backend profile bounds transport loss within the requirement;
  otherwise passed to S8
```

S7.R6 is the line between this document and rlm. rlm owns the composition of a chain: how reaction time and data age add up over input-triggered and timer-triggered steps (for timer boundaries the standard result is a period plus a response time per step: Davare et al. 2007; Dürr et al. 2019). nano-ros supplies only the per-step facts, measured on the RTOS. Becker et al. 2016 give the same terms for data age.

**Executor read points.** A message that arrives just after a level's worker has collected its ready work may wait for the next collection (Casini et al. 2019; Tang et al. 2020). W4 confirmed the nano-ros semantics in the executor (#6055). Under the defaults (direct semantics, trigger "any"), the worker re-picks after each callback, so an attributed arrival joins the pass it arrives in, and no extra pass is added. A step adds one pass of its level when the arrival cannot join mid-pass:
- an XRCE or uORB slot, unless `reprobe_each_callback` is on (default off);
- logical-execution-time semantics, or a narrow trigger;
- a slot already run in this pass (each entry runs at most once per pass);
- a gated slot (a sporadic budget, or a time-triggered window).

S7.R1 decides this per callback from those facts, and adds the pass only where one applies.

**Totality.** Every callback with a deadline reaches exactly one of S7.R1 to S7.R3 or S7.R5, then S7.R4 if a bound was computed. Every chain reaches S7.R6 or S7.R7. Every miss and drop requirement reaches S7.R8 or S7.R9.

**Lemmas.**
- **L7.1 Per-callback soundness.** Under A1 to A3, P-group, P-lock and L3.1, every job of κ completes within R(κ) of its release. Preemption-threshold analysis (Wang and Saksena 1999) with the full busy period (Davis, Burns, Bril and Lukkien 2007, who showed the first-job-only analysis of non-preemptive work is optimistic); the periodic resource model for served callbacks (Shin and Lee 2003); ROS 2 executor processing windows (Casini et al. 2019).
- **L7.2 Sustainability.** If a real execution time is shorter than C, or a real inter-arrival longer than T, no response time exceeds the bound (Baruah and Burns 2006). This is why the analysis needs every job of the busy period: with the first job only, non-preemptive work is not sustainable.
- **L7.3 No bound from an absent number.** Every verdict that states a bound computed it from stated facts only. A missing C, release, δ or kernel overhead makes the verdict unanalysable or tags the bound with the gap. It never enters as zero.
- **L7.4 Chain soundness.** If every step's R and δ are sound, the chain bound rlm composes is sound (rlm's composition lemma, which this lemma instantiates).

**Evidence.** L7.1 and L7.2: the cited analyses. The limited-preemptive fixed-priority analysis has a mechanised counterpart in Prosa (Bozhko and Brandenburg 2020), which is the reference implementation for golden values. Golden examples (W5) give R by hand for each rule. On QEMU (W8), the largest observed response time of every callback stays at or below R, and a callback built to miss misses. `levels::response_time` keeps its unit tests (levels.rs) as the seed.

**Code.** `levels::response_time` already computes S7.R1's core for band merging. W7 extends it with arrival curves, the backend and kernel terms, and served and EDF levels; adds a per-callback verdict; and hands each chain's step facts to rlm's chain composition.

### 3.8 S8 — The assurance plan

**Input.** Every requirement in the image: callback deadlines, chain latencies, miss and drop requirements, budgets, `supervise:` entries and FTTI hazards. M7's verdicts. M6's realization outcomes. The run-time mechanisms the image has: budget gates (`SchedClass::Sporadic`, kernel sporadic servers), `deadline_policy`, input admission, monitor rows (`contract_monitors`), `fault_reaction`. The safety profile's required modes per integrity level, when one is stated (section 7.3).

**Output M8.** For every requirement, a set of assurance modes, each with its mechanism and its evidence, or a finding. Written once per image as a build artifact a reviewer can read.

**Rules.**

```
  M7 says Meets,  every construct the verdict relies on is Native or Backfill (S6),  every C it used was measured
 ───────────────────────────────────────────────────────  [S8.R1]
  mode Construction;  evidence: the verdict, the C sources, the S6 outcomes

  a run-time mechanism is realized that bounds the violation:
    a budget gate (β Enforce or Reserve, realized) for overrun of the callback itself,
    deadline_policy skip_next or abort for its deadline,  admission at min_interarrival for an input
 ───────────────────────────────────────────────────────  [S8.R2]
  mode Runtime;  name what the mechanism sacrifices (a skipped or aborted job counts against the miss requirement)

  a monitor is realized for the requirement (a contract monitor row, or supervise: with a timer or executor mechanism),
  with a fault_reaction
 ───────────────────────────────────────────────────────  [S8.R3]
  mode Monitored;  detection time = the monitor's period + its own response time (S7, for an executor-run monitor)

  a monitor run by the executor
 ───────────────────────────────────────────────────────  [S8.R4]
  its own deadline becomes a requirement and enters S7 and S8;  a monitor may not supervise itself (refuse a cycle)

  a hazard with an FTTI
 ───────────────────────────────────────────────────────  [S8.R5]
  detection time (S8.R3) + reaction path latency (S7) + the reaction's release delay ≤ FTTI,  else refuse  (`ftti_budget`)

  the safety profile requires modes M for the requirement's integrity level,  the achieved modes do not include M
 ───────────────────────────────────────────────────────  [S8.R6]
  finding

  no mode
 ───────────────────────────────────────────────────────  [S8.R7]
  finding:  refuse on a safety image,  report otherwise                   (G6)
```

**Totality.** Every requirement is tried against S8.R1 to S8.R3 independently, and gets every mode it qualifies for, or S8.R7. S8.R4 adds requirements, and terminates because S8.R4 refuses cycles, so the set of monitors is well-founded. S8.R5 and S8.R6 add findings.

**Lemmas.**
- **L8.1 Coverage (G6).** Every requirement in the image has at least one mode, or a finding that refuses a safety image and is reported on any other.
- **L8.2 Mode soundness.** A requirement in mode Construction holds on the running image under A1 to A3 (L7.1, L7.4). One in mode Runtime holds up to the stated sacrifice. One in mode Monitored has each violation detected within its detection time, provided the monitor's own requirement is met (S8.R4).
- **L8.3 FTTI.** If S8.R5 passes, a fault is detected and its reaction completes within the hazard's FTTI, under the same assumptions as its terms.

**Evidence.** L8.1 by construction plus a property test that no requirement is left without a mode or a finding (W4). L8.2 from L7.1 and the mechanisms' tests. On QEMU (W8): inject an overrun, a burst and a missed deadline, and observe the enforcement and the detection within the stated times.

**Code.** The pieces exist and are not joined: `contract_monitors` (the monitor rows), `ftti_budget` (S8.R5, already a build error), `callback_record::check_model` (the refusal of unanalysable inputs on a safety image), and the budget gates and `deadline_policy` in the executor. W9 adds the plan itself as one artifact per image, written by `nros configure` beside the sizing descriptor, and the coverage check.

## 4. The composition theorem

**Assumptions.**
- **A1.** Every execution time C used bounds the real one (measured, from a tool, or stated; a missing C is never assumed).
- **A2.** Every external input honours its release keys (`min_interarrival`, `max_rate`, a reservation), and every transport delay δ used bounds the real one.
- **A3.** Every construct S6 relies on is Native or Backfill, and behaves as its row in G5 says.
- **P-group and P-lock** (section 3.2): every mutually exclusive group lies in one level on one core, and the executor lock is held for one callback at a time.

**Theorem.** If S1 to S8 satisfy their lemmas, and A1 to A3, P-group and P-lock hold, then on the running image:
1. every callback with verdict Meets(R) completes every job within R ≤ D of its release (L7.1);
2. every chain whose bound rlm composes from S7's step facts meets that bound (L7.4);
3. every requirement in mode Construction holds; every requirement in mode Runtime holds up to the sacrifice its mechanism names; and every requirement in mode Monitored has each violation detected within its detection time (L8.2);
4. every requirement has at least one mode, or the build was refused (safety image) or the finding reported (L8.1).

**Proof sketch.** By induction along the steps. S1 and S2 are total and sound in their releases and blocking (L1.1, L1.2, L2.2, L2.3). S3 and S7 together reach a sound fixed point (L3.1, L3.2, L7.1). The chain composition is rlm's and is sound given sound steps (L7.4). S8 assigns modes only where the premises of L8.2 hold. Each timing lemma instantiates a published analysis (cited in its evidence), so the induction adds no new timing argument; what this document adds is that every premise those analyses need is produced by a named rule, or refused.

Each degradation names which of A1 to A3, P-group or P-lock it weakens, and every verdict that rests on a weakened assumption carries that tag (P3).

## 5. Evidence plan

- The rules in this document are normative for nano-ros.
- Each rule id appears in the implementing code (`nros-orchestration-ir`, the executor, the RTOS realizer) and in the names of its tests.
- Lemmas about the construction (totality, determinism, coverage, no hidden concurrency, the projection never lowers urgency) get property tests first. Once S1 and S2 are stable, a small Lean model proves them and runs as a test oracle against the Rust code, in a separate directory with its own CI.
- Lemmas about timing cite the published analyses they instantiate (ROS 2 executor response-time analysis, chain-aware priority, cause-effect chain latency), and Prosa where it has a mechanised version. A step is mechanised here only if a safety argument needs it.

## 6. Transport: what the system guarantees end to end, over any RMW and link

> **Ruled (2026-12-10, user):** three views, with guarantees resting only on the realization (6.2); a conformance status per QoS policy and link class, checked at build time (6.4); and every RMW parameter below QoS treated as system configuration, read from the build now (6.6). The component model, the treatment of shared media, relays and loss, and the evidence levels (6.3, 6.5, 6.7) are proposed and not yet ruled.

### 6.1 The problem

ROS nodes are written to be portable: the same node runs over zenoh-pico, XRCE-DDS, Cyclone DDS, uORB or a user's own RMW, and over TCP, UDP, serial, CAN, IVC, RPMsg or a user's own link. A node states its needs as ROS QoS. But ROS QoS is a coarse feature set that an RMW is expected to implement: it says "reliable", not how many retransmission rounds, at what timeout, over which medium. And an RMW may implement a policy fully, partly, or not at all, and the answer can depend on the link: reliable delivery over TCP is a different thing from reliable delivery over a lossy serial line, and may not exist on a datagram-only CAN link.

nano-ros's aim is that the system guarantees things end to end. So the guarantee cannot come from the QoS a node asked for. It has to come from what the chosen RMW actually does on the chosen link and board.

### 6.2 Three views

| View | Written by | What it says | Portable |
|---|---|---|---|
| **Node** | the node author, in code | ROS QoS: reliability, history and depth, durability, deadline, lifespan, liveliness | yes: the same node on any RMW and link |
| **System** | the integrator, in the contract | end-to-end requirements: a chain's `max_latency`, `max_age`, and `drop` and `miss` | yes: they state outcomes, not mechanisms |
| **Realization** | derived, from the RMW profile, the link profile and the board's facts | for every hop, the components that actually run: queues, the tasks that drain them, retransmission, fragmentation, relays, the medium | no, by design: it is per deployment |

Neither the node author nor the integrator writes the realization. The derivation builds it, and **every guarantee rests only on the realization**. QoS shapes the realization (a depth becomes a queue size, "reliable" selects a retransmission stage) but is not itself a guarantee.

The same node, asking for `RELIABLE, KEEP_LAST(5)`, is realized differently on three deployments:

| Deployment | Realization (illustrative) |
|---|---|
| zenoh-pico over TCP | queue(5), the publishing call, TCP retransmission (bounded only with a link loss fact), the router as a relay, the read task, queue(5) |
| XRCE-DDS over serial | queue(5), stream history, heartbeat rounds, the serial FIFO, the agent as a relay |
| zenoh-pico over CAN | fragmentation into k frames, arbitration on the shared bus, and reliability as its profile states it, possibly unsupported |

The application code and the contract are the same in all three. The verdicts differ, and that is correct.

### 6.3 Components: one interface for every RMW and link (proposed)

Every element on a hop, whether a stage of a shipped backend, a link, a relay, a user's RMW or a user's link, is a component with one timing interface, in the sense of compositional performance analysis (Henia et al. 2005; Richter et al. 2002) and real-time calculus (Thiele et al. 2000):

| Part | Content |
|---|---|
| **Assumes** | the input event model (an arrival curve η), the largest message, and preconditions such as "at most N outstanding" |
| **Guarantees** | a delay interval [δmin, δmax], loss as (m, K) (at most m lost in any K), and the output event model |
| **Demands** | the tasks or polls it runs (release, placement, cost) and the locks it shares with callbacks |
| **Evidence** | declared, tested or measured, per claim (6.7) |

Two components compose only where the first's guarantee meets the second's assumption, as in assume–guarantee contracts. An XRCE reliable stream, for example, assumes no more messages in flight than its history; S3's arrival curve shows whether that holds, so a broken assumption is a finding, not a silent loss.

A component is described in one of two ways:

- **White box**, from a fixed set of kinds, each with one proven rule from an arrival curve in to a delay, a loss and an arrival curve out: `queue` (depth, policy), `server` (the task or poll that drains a queue), `link` (a medium), `retransmit` (timeout, rounds), `fragment` (one message into k frames), `relay` (a broker or agent). Shipped backends use this, so a reviewer can check the stated topology against the code.
- **Black box**: a user's transport states only the interface, with evidence. The derivation treats it conservatively (its output jitter is the input jitter plus δmax − δmin). A claim that is not stated is unbounded, never zero (P2).

Components come in two reusable layers. A **protocol** component (an RMW, shipped or custom) states its stages, its lowering of QoS (6.4) and the link classes it can run on. A **link** component (a shipped driver or the custom-transport vtable) states the medium: frame time or bandwidth, MTU, arbitration, loss model and any driver tasks. A CAN link profile is written once and serves zenoh over CAN and any custom RMW over CAN. The custom-transport vtable gets its profile beside its `abi_version`. Shipped and user transports use the same schema; nothing is privileged.

### 6.4 The RMW profile is a lowering table, and QoS conformance is checked at build time (ruled)

**Link classes.** A link profile names exactly one class, and the lowering table is keyed by class, so an RMW states its behaviour once per class rather than once per driver:

| Class | What the link gives | Examples |
|---|---|---|
| `stream` | ordered and reliable at the link | TCP |
| `datagram` | unordered and lossy | UDP |
| `serial` | a byte stream with no link reliability; the RMW frames it | UART |
| `frame` | a small MTU on an arbitrated bus, possibly shared | CAN, CAN FD |
| `shm-ipc` | shared memory between cores or virtual machines | IVC, RPMsg |
| `custom` | whatever the custom-transport vtable's profile states, as class facts | a user's link |

For each QoS policy and each link class, an RMW's profile states how the policy is realized, with one of four statuses:

| Status | Meaning | Example |
|---|---|---|
| **Native** | implemented, with its components stated | reliable over TCP: a retransmit stage |
| **Conditional** | implemented only under a stated link or board fact | XRCE reliable over serial: bounded only if the link states its most consecutive losses |
| **Approximated** | implemented with different semantics, which the profile states | KEEP_ALL under static pools becomes KEEP_LAST(pool size); a deadline detected by the executor monitor instead of the RMW |
| **Unsupported** | not implemented on this link class | reliable on a datagram-only CAN link with no stream mode |

This extends what exists: each backend already states the policies it honours (`supported_qos_policies`), and refuses an endpoint whose QoS it cannot honour (`IncompatibleQos`). That refusal happens at run time, when a node creates the endpoint, which is too late for a portable node. The derivation now checks every endpoint's requested QoS against the RMW and link the image uses, at build time:

- Native, or Conditional with its condition met: conforms.
- Conditional with its condition unmet, Approximated or Unsupported: a build-time finding naming the node, the policy, the RMW and the link, so the integrator learns before deploying, not when a node fails to start.

**Strictness.** A conformance finding is a warning by default. It fails the build on a safety image (one whose contract supervises a deadline, the same definition S1 and S8 use: a path carrying `supervise:`), and on any image that opts in with `[image.<id>] qos_conformance = "strict"` in `system.toml` (values `warn`, the default, and `strict`).

**Profile shape.** The schema is W11's; it holds to these rules:
- A hop's components are an ordered list in hop order, one list per direction.
- Component kinds are those of 6.3: `queue`, `server` (a task, or polled by the executor), `link`, `retransmit`, `fragment`, `relay`, and the black box.
- A parameter is a reference, never a value: a build knob by its name in the knob registry, a board fact by `board = "<key>"`. A literal value is a parse error (6.6).
- A Conditional status carries its condition as a boolean expression over facts, with conjunction and simple arithmetic, for example `ceil(max_message / fragment.mtu) <= queue.depth`.
- A `link` on a shared medium says `medium = "shared"` and names the bus facts table it is analysed with (6.5).

**Two checks, deliberately separate.** QoS conformance protects the node author's expectation that the policy they asked for holds. The end-to-end check (S3, S7, S8) protects the system's requirements, and depends only on the realization, not on whether QoS was honoured literally: a `drop` requirement can hold over a link the integrator states is loss-free even with best-effort QoS, and fail over a lossy link even with reliable QoS.

### 6.5 Shared media, relays and loss (proposed)

- **A shared medium is one resource.** A CAN bus or an Ethernet segment carries many hops, some from other images, and their frames interfere. The link component takes its kind's arbitration analysis (for CAN, response-time analysis over every frame identifier, Davis, Burns, Bril and Lukkien 2007; for switched Ethernet, network calculus) over every flow the system declares on that medium, plus background traffic the integrator states as an arrival curve. With no statement of background traffic, the medium is unbounded. So transport analysis runs at system scope, across images, which the system build already resolves.
- **Relays are unbounded unless stated.** The zenoh router and the XRCE agent are outside the analysis; a hop through one is bounded only when the deployment states the relay's facts.
- **Loss is (m, K) everywhere**, so lost messages and deadline misses compose by one rule (weakly-hard constraints, Bernat, Burns and Llamosí 2001; a lost packet is a miss in networked control). A reliable stage gives zero loss only when the link states its most consecutive losses and that is within the retransmission rounds; its delay then grows by up to that many timeouts. Without that fact, "reliable" means eventually delivered, not delivered in time, and the profile says so. The delivered rate of a topic is at least the publisher's rate times 1 − m/K, composed over the hops.

### 6.6 Below QoS: system configuration, read from the build (ruled)

What lies below QoS (heartbeat period, retransmission rounds, batching, history sizes, socket timeouts, a backend task's placement in the transport band) is RMW configuration that belongs to the system, not to the node. The derivation reads it from the image's resolved build configuration, never from a copy in the profile: the profile names the knob, and the value comes from the build. For example, zenoh-pico's socket timeout sets the drain period of its single-threaded mode, so a restated value could only drift. A later step may let the derivation choose these values to meet the end-to-end requirements (synthesis); for now they are facts.

### 6.7 Evidence and conformance tests (proposed)

Every claim in a profile carries its evidence: **declared** (the author states it), **tested** (a conformance test passes on QEMU) or **measured** (checked on the target board). One generic harness drives any component through its interface: it measures the largest delay under load, the loss under injected link loss, and each task's cost. User transports earn evidence the same way shipped ones do. A safety image accepts only tested or measured claims; elsewhere a declared claim is used and every verdict resting on it is tagged (P3).

### 6.8 How the derivation uses it

- **S3:** walks each hop's chain of components, transforming arrival curves and producing δ and (m, K). A pipeline's delay is the sum of its components' delays (simple and sound); network calculus's "pay bursts only once" can tighten it later (Le Boudec and Thiran 2001).
- **S7:** adds each component's demand as tasks at their placement; an RMW polled by the executor becomes an `io` pseudo-callback; shared locks become blocking terms in S2; shared media are analysed as resources.
- **S8:** gives each transport-borne requirement its assurance mode, by the evidence its claims carry.
- **QoS conformance** (6.4) runs beside them, at build time.

Related work: compositional performance analysis and SymTA/S (Henia et al. 2005; Richter et al. 2002) for components and their event-model interfaces; real-time calculus and modular performance analysis (Thiele et al. 2000; Wandeler et al. 2006); ROS 2 chains with communication delay (Casini et al. 2019; Kronauer et al. 2021, who measured that the delay between the middleware signalling new data and the client library taking it dominates for small messages, which is why the `server` stage is modelled); weakly-hard constraints (Bernat et al. 2001); AUTOSAR's timing extensions, which state timing constraints over event chains separately from their implementation.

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
- The transport profile (section 6) is an amendment to RFC-0071: a `[realtime]` section in `nros-rmw.toml` (the RMW's components, its lowering table per QoS policy and link class, its tasks), a link profile beside each link driver and beside the custom-transport vtable, and one reference document per RMW that states its lowering in prose.
- Contract extensions needed by section 6 (a link's most consecutive losses, a relay's facts, background traffic on a shared medium) are proposals to rlm, not keys nano-ros invents.

## 8. Still open

1. The exact schema of `[realtime]` in `nros-rmw.toml` and of a link profile: the component kinds' fields, the lowering table, and how a profile names a build knob.
2. Contract keys the transport needs that rlm does not have yet: a link's most consecutive losses, a relay's facts, and background traffic on a shared medium. These are proposals to rlm.
3. How task and component costs are measured and recorded per board, beside the callbacks' C (the same `[wcet]` profile, or one per component).
4. The analysis of each medium kind beyond CAN and switched Ethernet (serial, IVC, RPMsg), and of a medium shared with traffic outside the system.
