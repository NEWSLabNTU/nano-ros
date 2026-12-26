---
rfc: 0150
title: "The RTOS real-time foundation: a constructive derivation from ROS entities to RTOS guarantees"
status: Draft
area: runtime-api
since: 2026-12
last-reviewed: 2026-12-16
implements-tracked-by: [phase-601]
amends: []
supersedes: []
superseded-by: null
---

# RFC-0150 — The RTOS real-time foundation

> Amended 2026-12-17 (nano-ros #6880): ros-launch-manifest v0.3.48 retired the subscriber's `max_age` and
> the loss count `drop`; their successors `max_latency`, `max_outage`, `availability` and a topic's
> `lossless` replace them where this RFC names them, and the data age at a subscriber is bounded by
> `max_latency + max_outage`.

**Status:** Draft (2026-12-10). The scope, goals and units (sections 0 to 2) are agreed with the user; the
transport design (section 6) is ruled, its component model and evidence levels accepted for now; the resolutions in
section 7 are proposed. The rules of S1 to S8 are written (section 3).

This RFC builds on [RFC-0108](0108-executor-preemption-levels.md) (the callback record and preemption
levels), [RFC-0079](0079-priority-is-allocated-not-authored.md) (priority is allocated) and
[RFC-0052](0052-system-model-rtos-mapper.md) (the RTOS mapper). It writes the chain they implement as one
derivation with stated rules and properties, so that each step can be verified against its code.

## 0. Scope and the three documents

The real-time work is split by what each repository owns:

| Repository | Owns | Document |
|---|---|---|
| ros-launch-manifest (rlm) | Runtime-agnostic contract design and theory: the grammar, the meaning of each key, the composition theory, the derivation of chains and the path ranking | its grammar-schema and contract-semantics design documents, in review on the [ros-launch-manifest branch docs/grammar-schema-and-semantics](https://github.com/nano-ros-project/ros-launch-manifest/tree/docs/grammar-schema-and-semantics/docs/design) |
| play_launch | The Linux runtime: PREEMPT_RT, `SCHED_FIFO`/`RR`/`DEADLINE`, cgroup v2, the Linux realizer | its own foundation document |
| **nano-ros** | **The RTOS ports: Zephyr, FreeRTOS, ThreadX, NuttX, the POSIX host port, the executor, and the RTOS realizer** | **this document** |

This document takes from rlm, and does not redefine: the meaning of every contract key, the composition rules that are platform-agnostic, the chain derivation (`resolve_chains`) and the path ranking (`chain_aware_rank`). It defines what nano-ros adds: how those reach callbacks, executors, tasks and kernel constructs on an RTOS, and how each requirement is assured there.

## 1. Goals

### 1.1 What the foundation must achieve

**G1. Per-callback bounds.** For every callback with a deadline, derive an upper bound on its response time (release to completion) on the target RTOS and decide whether it meets the deadline. The bound counts the callback's own execution, interference from higher-priority work, blocking from non-preemptive work (run-to-completion dispatch, mutual exclusion, preemption thresholds), and the RMW backend's own work (its tasks, or its polling inside the executor) that shares the processor, as its transport profile states it (section 6).

**G2. End-to-end bounds.** For every event chain with a latency requirement, derive an upper bound by composing G1's per-callback bounds with the sampling delay at each timer boundary and the transport delay on each hop, using rlm's composition rules. Reaction time is the default meaning of a chain's `max_latency`; data age is bounded wherever a contract states it.

**G3. Reliability bounds.** For every loss or miss requirement (`miss`: at most N in any W, no more than K consecutive; a topic's `lossless` and a subscriber's `max_outage`, which replaced the loss count `drop` in rlm v0.3.48), decide whether the image can meet it, deterministically and conservatively, from the per-hop and per-callback guarantees and the transport facts.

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

The unit of causality and the unit of dispatch are different, and the derivation keeps both. Why each structural choice beats its alternatives is argued in section 9.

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
  (Unanalysable if any member of I is, or I is empty; otherwise S1 states no
   release and the fixed point derives one stream per issuer, see the note below)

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

**A sampled subscription on an in-image topic (#6789).** Under S1.R2, a sampled subscription (`sampled: true`) with no release key of its own, on a topic the image itself publishes, inherits its publishers' release by S1.R7's rule, with I the callbacks that carry the publishing paths; it is Unanalysable if any member of I is, or if a publishing path is carried by no callback. The topic's `rate` does not release it; S3.R2 checks the rate against the publishers. A topic published only from outside the image takes the input's own keys and then the topic's `rate`, in S1.R5's order, and is otherwise S1.R6's gap. A triggering subscription's inheritance is S3.R1's refinement, tracked in #6066.

**An inherited release is a fixed-point fact, never an S1 one (#6812).** With every member of I bounded, the subscription's arrivals are the union of the publishers' streams, each released after that publisher's response: two publishers can publish at the same instant, and each stream's jitter is at least J + R of its publisher. S1 knows no R, so any S1 number is either low (the least spacing, with J and no R) or a minimum distance of 0. S1 therefore states no release for it: ρ(κ) is Unanalysable, marked "derived later" by its source (the publishers). The record keeps I as `inherited_from`, the implicit D at the least spacing among I, and that spacing for a release that inherits from it in turn, so the fixed point has what it needs. The fixed point gives the subscription one sporadic stream per publisher, at that publisher's (T, J + R), and the analysis charges their sum. A consumer that runs before the fixed point, the placement trial (S2.R13) or the contract-monitor check, charges it as unbounded: a free node carrying it is not placed, and a core it is pinned to is refused. When the fixed point cannot bound it, the realized level reports an unbounded release under the code S1's unanalysable inputs take (`rt-unbounded-release`), on every image, whether or not anything it delays states a requirement. A client response's "least among I" has the same defect; #6813 tracks it.

**The deadline and the cost.** For every callback κ, with carried(κ) = { p : carries(κ, p) }:

```
  D(κ) = min( { L(p) : p ∈ carried(κ), L(p) stated }  ∪  { max_response(e) } )       when that set is non-empty
       = T, Tmin or P                                                                 otherwise, for Periodic, Sporadic, Served (an implicit deadline)
       = undefined                                                                    otherwise

  C(κ) = Σ_{p ∈ carried(κ)} C(p)        when carried(κ) is non-empty and C(p) is known for every p ∈ carried(κ)
       = undefined                     otherwise
```

An empty carried(κ) gives an undefined C(κ), not a zero one: a callback that runs no path states no cost, and an
empty sum would claim it costs nothing.

**Rounding (#6559).** M1 holds whole microseconds, and each quantity is rounded in the direction that can only make the analysis more pessimistic: C and J round up, because each is an upper bound; T (or Tmin) and D round down, because each is a lower bound on the time available. A value within float noise of a whole microsecond is that microsecond. A budget Q and its period P are rounded to the nearest microsecond: no direction is safe for both the callback a reservation serves and the callbacks it interferes with, so that rounding is a known approximation, not a bound. The realization (S6) takes a node's period and deadline by the same rule, rounded down, so the kernel is never handed a longer period or a later deadline than the contract states.

**The refusal.** On a safety image (one whose contract supervises a deadline: a path carrying `supervise:`), a callback with ρ = Unanalysable refuses the build, naming the callback and the keys that would bound it. On any other image it is reported as a degradation. A release derived later (#6812) is an exception only where the fixed point follows on the same image: a road that derives the schedule runs the real-time driver, whose fixed point bounds it or reports it as an unbounded release. When the fixed point leaves it unbounded on a safety image, the driver re-makes this same refusal, with the same kind and text, among the derivation's refusals every road stops on. It is a refusal, not a lint, so an image's `[lints]` table cannot lower it, and the skip creates no escape; the `rt-unbounded-release` finding stays, and is what a non-safety image sees. A road that does not derive the schedule (no callback group reaches it, or every placement is authored) refuses it here, like any other unanalysable callback. No report of S1 carries a release derived later: the fixed point bounds it or reports it.

**A client response is not given the least period among I (#6813); the fixed point derives it (#6814).**
The earlier reading of S1.R7, "its period is the least among I", is low. The responses are the union of every
issuer's stream: two issuers can release two responses 0 apart. Each response also comes after its issuer's
own response, the request hop, the server's response and the reply hop, so its release jitter is at least
J + R of the issuer. S1 knows no R, so an inherited release is a fixed-point fact, never an S1 one: with every
member of I bounded, S1.R7 keeps I (`inherited_from`), the request source and the client's servers
(`service_peers`), and states no release. The fixed point then gives the response one sporadic stream per
stream of each issuer i, two `after` hops (`Check/Arrivals.lean`):

```
  T = T_i,   J = J_i + R_i + R_server (+ the session's deferral on each write, when the board states one)
```

The request and the reply are in-image hops, whose delivery each response time already charges, as for a
topic; R_server is the worst in-image server's verdict in the same round. A server with no release key of its
own whose every client is in the image is released the same way: one stream per request stream of each
client, at (T_i, J_i + R_i), on the server's one dispatch slot. A slot that takes one message per dispatch
(a server's requests, a client's responses) with more than one stream is **refused** for now: the analysis
does not yet charge the pass each queued message ahead costs, and the proof does not cover that case
(#7564), so only a single stream is bounded until it does. A server in another image,
an issuer or a server with no bounded response, or an absent deferral holder leaves the client's response
unanalysable, naming the gap; until a stream is bounded the analysis **refuses** the client's own verdict,
and on an image that supervises a deadline it stops the build (RFC-0108 D1). The streams have the status of a
subscription's per-publisher streams: the equations are proved (`Streams.check_sound`, the cyclic case for a
server in the loop), the step from their least fixed point to every run (the trace theorem
`Check/FixedPoint.lean` names) is not yet. A client that blocks for its reply inside a callback is a mid-run
wait, and stays refused.

**Totality and determinism.** Every endpoint and every path matches exactly one of S1.R1, S1.R2, S1.R7, S1.R8, S1.R9 or S1.R10. Every callback from S1.R2 gets exactly one release, because S1.R3 to S1.R6 are tried in order and S1.R6 has no premise beyond the failure of the others. D and C are functions of carried(κ). So M1 is a function of M0 and W.

**Lemmas.**

- **L1.1 Coverage.** Every entity the executor can dispatch yields exactly one callback, and every path whose trigger is `Timer` or `Input` is carried by at least one callback: exactly one for a timer path and for a path with one input, one per input otherwise (RFC-0150 7.2).
- **L1.2 Release soundness.** Under assumption A2 (every input honours its contract), the releases of κ lie within ρ(κ): consecutive releases of a Periodic callback are T apart with at most J of release jitter; those of a Sporadic one at least Tmin apart; a Served one consumes at most Q per window of P.
- **L1.3 Deadline tightness.** D(κ) ≤ L(p) for every carried path p that states L(p). A callback is never given a looser deadline than any path it runs.
- **L1.4 Cost conservatism.** Under assumption A1 (every C(p) bounds the real execution time), C(κ) bounds the work of any single release of κ, because one release runs at most every carried path once. Rounding C up keeps this: the whole-µs C is never below the bound it came from.

**Evidence.** L1.1 and determinism: property tests over generated SystemModels (W4), comparing the callback set with the dispatch table the code generator emits. L1.2: the meaning of each key (ros-launch-manifest's contract semantics) plus trace properties on targets (W8). L1.3 and L1.4: immediate from the definitions; property tests check the code computes exactly these.

**Code.** `nros-orchestration-ir::callback_record` (`callback_records`, `check_model`, `unanalysable_degradations`). Today the carry relation is implicit in the D and C computation; W4 makes it an output so the lemmas can be tested directly.

#### S1 input: the endpoint inventory (ruled 2026-12-10)

S1 reads each node's endpoints from M0, and the rest of the derivation is sound only if those are the endpoints the image creates. The code creates them through the standard ROS API: a topic is a run-time string, QoS a run-time value, and a call may sit in a callback, a branch or a loop. So the endpoints are not read from the source. They are declared in the contract, observed by the metadata probe (which runs the node's code against a recording backend), joined at build time, and held at run time.

The user ruled that a nano-ros image carries the full real-time property: every endpoint is bounded, and a case that cannot be bounded is refused, on every image whose contract declares endpoints. An image with no contract declares nothing and claims no real-time property; nothing here applies to it.

**The declaration.** For each node instance n, the contract declares a finite inventory I(n). Each entry is one of:

```
d ::= Endpoint(kind, type, topic, qos, when, count)        when ∈ { init, deferred },  count ∈ ℕ≥1
    | OneOf(select, [Endpoint, ...])                        1 ≤ select ≤ number of members
```

- `when: init` (the default): created before the executor's first spin, which is where ROS code normally creates endpoints (in the node's constructor).
- `when: deferred`: created later, for example lazily inside a callback. The probe does not run callbacks, so it cannot see these.
- `count`: the most instances of this endpoint the node creates (default 1); for `init`, exactly that many.
- `OneOf`: a choice the code makes at run time from a finite set, for example reading `camera_info` and then subscribing to the image topic, and type, that matches a supported encoding (image_transport's raw and compressed transports have this shape). At most `select` members are created.

A topic is a RESOLVED name. There is no pattern and no unbounded count: an endpoint whose name or number is not fixed by the declaration has no entry, so S1.R13 and S1.R16 refuse it.

**Name resolution.** A probe row carries the name as the source spells it. It is resolved per node instance by ROS's rule: expand against the instance's namespace and node name (`nros_core::names::expand_name`), then apply the instance's remaps in order, the first whose source matches the expanded name. Both inputs are in the resolved SystemModel, so the result is a function of the row and the instance. A component that runs as several instances has its probe rows resolved once per instance.

**Rules: at build time.** Let Rows(n) be the probe's rows for instance n after resolution, each with (kind, type, topic, qos).

```
  r ∈ Rows(n),  no entry of I(n) and no member of a OneOf in I(n) has r's (kind, type, topic)
 ───────────────────────────────────────────────────────  [S1.R11]
  refuse: "n creates an endpoint the contract does not declare", naming r

  d = Endpoint(…, when = init, count = c) ∈ I(n),  |{ r ∈ Rows(n) : r matches d }| ≠ c
 ───────────────────────────────────────────────────────  [S1.R12]
  refuse: "n declares c, creates k", naming d   (k = 0 is "declared but not created")

  d = Endpoint(…, when = deferred, count = c),  more than c rows match d;
  or  g = OneOf(select = s, …),  rows match more than s members of g
 ───────────────────────────────────────────────────────  [S1.R13]
  refuse, naming d or g and the rows

  r matches d,  r.qos is not compatible with d.qos (the request-offered rule of section 6.4)
 ───────────────────────────────────────────────────────  [S1.R14]
  refuse, naming the policy
```

Every resolved row matches at most one entry, because the declaration may not list one (kind, type, topic) twice; a contract that does is refused when read.

**Rules: what S1 builds from it.** S1.R2 builds a callback for every input entry, `init` and `deferred` alike, and for a OneOf:

```
  g = OneOf(select = s, members m_1 … m_k) ∈ I(n),  the m_i are inputs
 ───────────────────────────────────────────────────────  [S1.R15]
  build s callbacks κ_g,1 … κ_g,s;  each carries the paths of every member,
  with ρ the most frequent member release (the least T, Tmin or P),
  C the largest member cost, and every buffer sized for the largest member type
```

A deferred endpoint is analysed as if it existed from the first release. That is conservative: more work never shortens a response time (sustainability, L7.2).

**Rules: at run time.** The executor embeds I(n) (it already embeds the declared QoS table) and checks every registration against it. The first spin seals the init phase.

```
  a registration (kind, type, topic, qos) by n,  and any of:
    no entry or member of I(n) has its (kind, type, topic);
    its entry is init and the seal has passed;
    it would exceed its entry's count, or its OneOf's select;
    its qos is not compatible with the entry's (depth, reliability, durability, deadline, liveliness, lifespan)
 ───────────────────────────────────────────────────────  [S1.R16]
  the registration fails with an error naming the entry and the reason; nothing is created

  the first spin of n's executor,  an init entry of I(n) with fewer registrations than its count,
  unless the census waives the entry and it has none
 ───────────────────────────────────────────────────────  [S1.R17]
  the spin fails with an error naming the entry
```

**Lemma L1.5 (inventory).** On a running image whose build passed S1.R11 to S1.R14, every endpoint that exists is an instance of an entry of I(n), within its count and its OneOf's select; and after the first spin every init entry has exactly its count, or, when the census waives it (`[census.waive]`), none or exactly its count: a waived endpoint is one the code may not create, and the build's join already accepts that (S1.R12). So the callbacks S1 built are the callbacks that can run: none is missing (S1.R12, S1.R17) and none is extra (S1.R11, S1.R16).

**Evidence.** S1.R11 to S1.R14: tests over probe rows and contracts, including a remapped multi-instance component, a deferred publisher, and a OneOf pair. S1.R16 and S1.R17: executor tests that register an undeclared endpoint, a late init endpoint, one instance too many and two OneOf members, and see each fail; and a waived init entry with none, all and part of its count. L1.5 then follows from the rules.

**Code today.** The join is `nros-cli-core::contract_join`. It matches on (kind, type, resolved topic) but refuses rows behind a remap or a relative name on a multi-instance component, and an unmatched row only raises `undeclared_endpoints`, which turns sizing to its worst case and never fails the build. Nothing detects a declared endpoint that is never created. The run-time half is `nros-node::declared_qos`: every registration already looks up its declared row, but checks only depth, reliability and durability, and lets a registration with no row through.

### 3.2 S2 — From callbacks to the dispatch structure

**Input.** M1, the callback groups each node's code declares (with their type, mutually exclusive or reentrant, their members and their task binding), the model's group-to-task bindings, the authored sched tasks, and the target's capability record (`SchedCaps`).

**What a group means.** A mutually exclusive group is a guarantee about time: **at most one callback of the group runs at any moment.** Keeping the whole group on one level of one core (S2.R12), so that one worker runs it to completion, is how S2 enforces that today; it is a construction, not the definition. Any other construction that keeps the guarantee is admissible, such as Option A's ceiling per group (9.16). The guarantee is a scheduling one, not only a memory-safety one, so it holds in Rust as in C and C++:
- a callback runs whole, never interleaved with another member;
- messages are taken in order;
- non-reentrant hardware and foreign code are not entered twice;
- the group adds no lock-blocking term;
- the group runs on one stack;
- its behaviour is deterministic.

**Where membership comes from.** A group's members come from the code, in every language (C, C++ and Rust), and are extracted at build time from each registration site; no configuration file declares them. A callback the code registers in no group is in its node's default group (S2.R2). A callback whose group the extraction cannot work out refuses the build, naming the callback, on every image (#6693).

> **Ruled (2026-12-15, user, relayed by the 241 manager):** membership from the code on every road, refusal when it cannot be worked out, no `system.toml` declaration; groups kept for Rust; and the definition above, with one task per group as today's enforcement rather than the definition.

**The core count.** `SchedCaps.n_cores` is the number of cores in the SMP domain that one image's kernel schedules; a lockstep pair counts as one. Two sources state it. The board descriptor states `[board.sched] cores`. The image's resolved kernel configuration states it too (`CONFIG_MP_MAX_NUM_CPUS` on Zephyr), and that value wins, because the build is what runs (6.6). A build count below the board's is legitimate: the image uses fewer cores, and there is no finding. A build count above the board's refuses the build on any image, naming both sources, because such an image is defective, not merely unanalysable: its kernel waits for cores that do not exist. With neither source stated, `n_cores` is unknown, and an authored core pin on that image is a finding, since nothing can check it. An emulator's core count is never a source; it is checked against the descriptor, so that a run that cannot exercise the placement is reported.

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

**The default task.** S2.R5's default task is the image's boot sched task: the first row of its resolved
sched-task table (`sched_tasks[0]`), the one `run_sched_tasks` starts first. An image with no authored task has
one task, the synthesized `default`, and it is that one. Both entry roads place an unbound node there through
one rule, `ResolvedSchedTaskTable::placement_of`, and report the placement as "no task binding" (#6664).

**A partly bound node (S2.R5 degraded).** A node may bind some groups to a task and leave other callbacks in no
group. S2.R2 puts those callbacks in the node's default group, and S2.R5 would put that group on the default
task. The executor builds a node on the task its bound groups name and cannot dispatch part of it on another,
so the ungrouped callbacks run on the node's task instead. This is a degradation, reported per callback at
registration ("in no callback group, so it runs on this sched task with its node's bound groups"); it is not
refused, because it is the common shape of a node that groups only its real-time callbacks. A node whose
groups bind it to two different tasks is a split node: the C and C++ entries give it a scheduling context per
group, and a Rust entry, which has no such path, refuses the build naming each binding.

S2.R10 and S2.R11 give one non-preemption relation for both causes of blocking: sharing a worker, and sharing a mutually exclusive group. Today the code computes the two separately (#6065).

S2.R12 is how exclusion is enforced. The executor does not check group exclusion when it dispatches. A group is exclusive only because its members share one level, so one worker runs them in turn. Anything that moves one member to another level breaks it silently: a per-handle scheduling-context binding (#6076), and a per-callback rank binding (#6075) if it splits a group. So the derivation keeps a group in one level or refuses the build. It never relies on a dispatch-time check that does not exist.

**Totality and determinism.** Every callback reaches exactly one of S2.R1 and S2.R2, exactly one of S2.R3 to S2.R5, and, for a task that states a core, exactly one of S2.R6 and S2.R7. excl and NP are defined by their premises alone. S2.R12 either merges a group onto one level and core, or refuses.

**Lemmas.**

- **L2.1 One home.** Every callback has exactly one group, one task and one core (the last possibly through a reported degradation).
Both lemmas below have two preconditions. **(P-group)** every mutually exclusive group lies in one level on one core (S2.R12). **(P-lock)** an executor-wide lock is held for one callback at a time, never across a whole dispatch pass. Where P-lock fails, blocking is a pass, not one callback (#6077). W4 confirmed that every shipped runner (the FreeRTOS, NuttX and Zephyr runners and the Rust levels) sets the thread identity, and that a timer, subscription or service callback runs with the lock released. Two tests now hold that for the two pass functions every shipped runner ends in, the boot level's and a spawned level's, on each path a pass runs a callback from (#6327): `a_waiter_gets_the_lock_between_two_ready_callbacks_of_one_pass`, and `a_lock_with_no_thread_identity_is_held_for_the_whole_pass` for the lock a runner must not install. It missed the end of a pass, which serves parameter requests, then lifecycle requests, then each component's `tick`, and did so under one hold (#6820). Since #6820 the lock is given up between two of these **pieces**: one request of one parameter service with all its on-set callbacks, one request of one lifecycle service with its transition callback, or one component's tick. So P-lock holds for a pass's tail only when each piece is counted as a callback and the port hands the lock to the waiter at that release; otherwise S7.R1-tail charges the tail (#6820). Measured on Linux: the POSIX port's priority-inheriting mutex hands it over; a plain pthread mutex does not, for a waiter on another core. That observation is not a guarantee: under `SCHED_OTHER` a priority-inheriting futex can still let an equal-priority releaser barge, so the POSIX port states no handoff. A port states the handoff (`SchedCaps::same_core_lock_handoff`) only with a port test. FreeRTOS states it: on mps2-an385 an urgent level waits for one 20 ms piece with the release and for both with the lock held whole (`freertos_pass_tail_hands_the_lock_to_an_urgent_waiter`, #6820). No other port does yet. Each piece is a job of its level: every level ticks its own components, and only the boot level serves parameter and lifecycle requests. The hold that carries a piece also carries the executor's chores and its idle polls of the service servers it serves. On the boot level, the contract-monitor check at the head of the pass runs under the same hold as the tail. How long a more urgent waiter can wait for that hold is not assumed: the executor states it as one fact, its pass-tail behaviour (the tail released per piece or held whole, and whether a release hands the lock to the most urgent waiter), and S7.R1-tail charges what it states. #6077 applies only to a runner outside the tree. A pass that owns its executor (`spin_once`, `rclc_executor_spin_some`) holds the lock across all its callbacks, so a runner must not spin one on an executor that levels share.

**(P-wake)**, the user's direction of 2026-12-16, relayed by the manager session and posted on #6820 and #6832: every wake of a level is either a release of one of its members (a message, a request, a timer, a guard condition a member waits on) or a firing of a **named periodic source with a stated period**: the transport's polling and keepalive (one source each, its period from the RMW's knobs, emitted into the IR as the runtime uses it, defaults included) and a monitor's check (its row's period). Periodic sources are never merged into a level rate, and no anonymous idle cadence wakes a level. A component's `tick` is event-driven: it runs once at the end of a pass that ran one of that component's own callbacks, and at no other time; a component that needs periodic work declares an ordinary timer. A component that has a tick but declares nothing that can run one of its callbacks would never tick, so it is **refused**: at registration, and at build time where the model shows it. Every wake costs one pass's overhead (the chores, the idle service polls and the monitor check, S7), so the pass-overhead load on a level is the sum over its sources of each source's releases times that overhead, each source at its own rate. P-wake is a fact a runner states and a test pins, like P-lock. The executor states its sources (`nros_node::executor::wake_sources::WAKE_SOURCES`, #6832) and the analysis reads them as `rta::PassWake`: a **drain** wake (link traffic on a backend that accepts the link callback, `[rmw.realtime] link_callback`; a session's own deadline at `[rmw.realtime] session_deadline`) is charged as a session drain job, and a **turn** wake as one more job of the level it wakes, costing that pass's overhead, additive to the passes releases cause. A source that fires per contract row (a monitor window, a supervised route's deadline) is resolved against the rows of the node the executor runs, and dropped where there are none. A turn source with no stated rate is a `wake-rate` gap naming the source and where it is raised. An executor that cannot name a wake refuses every verdict on its core under S7.R1, rule "every wake of a level is a release of one of its members or a named source with a stated rate (P-wake)", construct "a wake with no named source and no stated rate", naming the session. An executor that states nothing leaves the term out, as before it was stated.

- **L2.2 No hidden concurrency.** Under P-group, two callbacks run at the same time only if they are on different cores, or at different levels on one core with one preempting the other, and they are not related by excl.
- **L2.3 Single blocking.** Under P-group and P-lock, and fixed-priority preemption between levels on one core, a release of κ is blocked by at most one release of a callback κ' with NP(κ, κ') and κ' less urgent. So its blocking is at most B(κ) = max { C(κ') : NP(κ, κ'), κ' less urgent }, plus a less urgent level's pass-tail hold as S7.R1-tail charges it from the executor's stated pass-tail behaviour. Under P-group, every excl pair shares a level, so the group part of NP is contained in the worker part, and the bound is preemption-threshold blocking.

**Evidence.** L2.1 and L2.2: property tests over generated group, task and core configurations (W4). L2.3: preemption-threshold scheduling (Wang and Saksena 1999) for the worker part, and the stack resource policy (Baker 1991) for the group part, which bound blocking to one lower-priority critical section; the ROS 2 executor analyses (Casini et al. 2019) for run-to-completion dispatch. W4 confirmed against the executor that exclusion holds only through the shared level, not through a dispatch-time check (#6055). That is why S2.R12 and P-group exist. W4's no-hidden-concurrency property checks that every group's members map to one level. Where P-lock fails (#6077), S7 charges a whole pass as blocking until it is fixed.

**Code.** Groups and bindings: `nros-orchestration-ir::entry_groups` (one map for the three build roads) and `CallbackGroupDecl`; tasks: `derive` and the sched task table; placement: `rtos_realizer` (`SchedCaps`); the two blocking terms today: `RealizedNode::blocking_us` and `levels::response_time`.

### 3.2a Worked examples of S1 and S2

Each example below is a test. Its fixture is a named constructor in
`packages/core/nros-orchestration-ir/tests/rtf/fixtures.rs`, and its whole S1 then S2 outcome is the golden
file `tests/rtf/golden/<name>.yaml`, compared byte for byte (`NROS_BLESS=1` rewrites it, and a missing file
fails). The tables quote the outcome; times are in milliseconds. "Default group" is the node's default group
(S2.R2), and "derived" is S5's task (S2.R4).

**`timer_chain`: a timer chain.** A camera timer feeds a detector, and the detector feeds a planner.

| callback | rule | ρ | D | C | group, task |
| --- | --- | --- | ---: | ---: | --- |
| `/camera/grab` | S1.R1 | Periodic(33.3, J 2) | 10 (stated) | 0.8 | `cam`, derived |
| `/detect/img` | S1.R2, S1.R4 | Sporadic(33), from `min_interarrival` | 40 (stated) | 9 | `vision`, derived |
| `/plan/det` | S1.R2, S1.R5 | Sporadic(33.3), from the topic's rate | 60 (stated) | 4 | default group, default task (S2.R5, reported) |

The planner's code declares no group, so it falls to its node's default group. The derivation does not
cover that group, so S2.R5 degrades it to the default task and reports it.

**`sync_chain`: a sync chain.** One `sync:` path fuses a lidar and an IMU, and its output feeds a controller.

| callback | rule | ρ | D | C | group |
| --- | --- | --- | ---: | ---: | --- |
| `/fuse/lidar` | S1.R2, S1.R5 | Sporadic(100), the topic's rate | 50 | 3 | `sensors` (reentrant) |
| `/fuse/imu` | S1.R2, S1.R5 | Sporadic(10), its own `max_rate` over the topic's 200 Hz | 50 | 3 | `sensors` (reentrant) |
| `/ctrl/pose` | S1.R2, S1.R4 | Sporadic(100) | 20 | 0.7 | `loop` |

Both inputs carry the fused path, so each one's cost is the whole path. A `max_rate` is the input's own
bound, so it wins over the topic's rate. The reentrant group still makes the two exclusive within their
task (S2.R9).

**`service_round_trip`: a service.** A 5 Hz timer issues requests on a client to a router's server.

| callback | rule | ρ | D | C |
| --- | --- | --- | ---: | ---: |
| `/mission/tick` | S1.R1 | Periodic(200, J 0) | 200 (implicit) | 0.15 |
| `/mission/ask` | S1.R7 | Inherited({`/mission/tick`}): one stream at (200, J + R_tick + R_route), derived by the fixed point (#6814) | undefined | undefined |
| `/router/route` | S1.R2, S1.R4 | Sporadic(200) | 25, its `max_response` under the path's 80 | 6 |

The response callback carries no path, so carried(κ) is empty and C is undefined (see C(κ) above). The tick
and the response share the `mission` group, so they exclude each other (S2.R8).

**`orphan_client`: a client nothing issues.** No path of `/probe` names the client among its outputs, so the
inherited set is empty and S1.R7 gives `Unanalysable("no path issues its requests")`. Nothing on the image is
supervised, so this is a reported degradation, not a refusal.

**`multi_input_no_sync`: several inputs, no `sync:` (7.2).** One `select` path (`max_latency` 10) is released
by two inputs. `/mux/auto` is Sporadic(20) (S1.R4). `/mux/teleop` states no bound, so it is Unanalysable
(S1.R6). Both carry the path, so both get D 10 and C 0.12. Only the unbounded one is degraded.

**`shared_callback_two_chains`: one callback in two chains (7.1).** `/hub/state` (Sporadic(10)) runs a
`steer` path (`max_latency` 10, C 0.4) and a `log` path (`max_latency` 100, C 0.2). It is one callback
carrying both paths: D = min(10, 100) = 10 (L1.3), and C = 0.4 + 0.2 = 0.6, because one release runs both
(L1.4).

**`safety_refusal` and `safety_refusal_unsupervised`: the refusal.** The same node, with a timer path and an
input `/guard/cmd` that states no bound. With `supervise:` on the timer path, the image is a safety image and
the outcome is `refused`. It names `/guard/cmd` (S1.R6) and the keys that would bound it,
`arrival_curve.min_interarrival` and `max_rate`. Without `supervise:`, the same input is a degradation and the
outcome is `ok`.

**`safety_refusal_every_callback`: every refusal at once.** A supervised image with three unanalysable
callbacks: an unbounded input (S1.R6), an action server (S1.R8) and an aperiodic path (S1.R10). The refusal
lists all three, each with its rule. A refusal never stops at the first.

The goldens `timer_fan_out` (S2.R3, S2.R6, a client inheriting a timer) and `mixed_releases` (every release
kind; S2.R7 and S2.R9 on a target without affinity) complete the set.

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

  κ reads t with KEEP_LAST(d), and t's publishers' streams i fill it, one copy κᵢ of κ per stream
 ───────────────────────────────────────────────────────  [S3.R7, shared queue]
  no queue-overwrite loss iff Σᵢ ηᵢ(R) ≤ d,  R = maxᵢ R(κᵢ)             (every stream fills the one queue while any copy is served)
```

S3.R1 refines S1's release of a subscription callback when the contract states no key on it (#6066): the subscriber of a 10 Hz timer path is sporadic with T = 100 ms and the publisher's response-time jitter, not unanalysable.

**A stated topic rate against the image's publishers (#6789).** When a topic states a `rate` and the image publishes it, S3.R2 checks the rate against the summed rate of the in-image publishers, read before any response time moves them. Greater than the stated rate: the reader's verdict is Refused, naming the stated rate and each publisher with its period, since the stated rate claims fewer arrivals than the image produces. At most the stated rate: η_t is S3.R2's derived model, which is tighter and true. A publisher whose rate cannot be decided (no bounded release, or a merge at distance 0 whose events may coincide) leaves the check unable to run: the reader gets the gap `topic-rate`, "the stated rate of `t` is unchecked: `p` has no decidable rate", a missing fact rather than a refusal, and its η stays the derived model, unbounded included. A stated rate never replaces a derived model. It decides alone only for publishers outside the image (S3.R4).

**S3 and S7 form one fixed point.** S3.R1 needs R from S7, and S7 needs η from S3: the jitter of an output depends on the response time of the callback that produces it. This is holistic analysis (Tindell and Clark 1994). Iterate: start with every output jitter at the publisher's own release jitter, compute S7, recompute S3, repeat. Every term is monotone non-decreasing in the jitters, so the iteration converges to the least fixed point or passes a bound. The bound is a callback whose R exceeds its D, or whose jitter exceeds a stated horizon; then the iteration stops, the affected callbacks get the verdict "misses" (S7.R2), and nothing downstream of them is reported as meeting.

**Which window a count is over (#7192).** Two counts of a stream's releases are in use, and each answers a different question. η(Δ) = ⌈(Δ + J)/T⌉ counts a **half-open** window [t, t + Δ): a release at exactly t + Δ belongs to the next window. It is the count for every interference sum and busy period: S7.R1's busy period and its jobs, and a link's FIFO busy period (S3). The count ⌊(Δ + J)/T⌋ + 1 is over a **closed** window [0, Δ]: what has arrived by an instant, inclusive. It is the count for a start time (a job starts after every release at or before its start, the tie rule of #7154) and for an occupancy at an instant. A job's preemption after it starts takes both: the releases in (s, f) are η(f) minus the closed count at s.

An occupancy check may still use η when the item provably leaves before its window ends, and every one in the analysis does. A sample leaves a queue at its reader's job start, no later than its arrival + R − C, and with C ≥ 1 µs the samples a later arrival finds arrived in [a₀, a₀ + R − C], which is ⌊(R − C + J)/T⌋ + 1 ≤ ⌈(R + J)/T⌉ of them. That covers S3.R7, its shared form, a route's queue term, and a transport queue in front of a task. A poll drains what arrived since the last read; with one order at an instant and whole microseconds, those arrivals lie in a half-open window of P + R. Every argument rests on C ≥ 1 µs, so a stated execution time of 0, a callback's or a backend task part's, is refused, and an unknown one is left out. A new occupancy check takes η only with this argument written beside it, and each count is pinned by a test at a window of exactly k·T.

**Totality.** Every subscription callback reaches exactly one of S3.R3, S3.R4 or S3.R6. S3.R5 and S3.R7 add findings and loss conditions and never remove a model.

**Lemmas.**
- **L3.1 Arrival soundness.** Under A1 (C bounds the real execution time) and A2 (every external input honours its keys), and with every δ a true bound, the releases of every subscription callback in any window of length Δ are at most η_κ(Δ).
- **L3.2 The fixed point is sound.** The least fixed point of S3 and S7 upper-bounds every response time and jitter; stopping early at the bound refuses or degrades, and never reports a bound that was not reached.
- **L3.3 Overwrite loss.** Under L3.1, a KEEP_LAST(d) queue on a callback that meets S3.R7 never overwrites an unread sample.

**S3.R7 in the analysis (#6304).** The check runs with S7, which holds both of its inputs: η_κ is the callback's arrival and R(κ) its bound. A queue whose depth is stated and fails η_κ(R(κ)) ≤ d is a finding with the dim `queue-depth`: up to η_κ(R(κ)) − d unread samples in a row are overwritten, which is the m of the drop requirement's (m, K) that S7.R9 reads. A finding is not a refusal and does not change the verdict on R: the deadline can be met while samples are lost. A subscription whose depth, arrivals or R is unknown is a gap of the same dim, never a silent pass. On a plain image the gap is reported; a safety image holds both the gap and the finding to deny. RMW read and write buffers are the same check one stage earlier (section 6.7a's queue row) and are not yet wired to an image.

A subscription with several in-image publishers is analysed as one copy per publisher's stream, each with that stream's arrivals, and every copy drains the one queue (#6784). Judging a copy's ηᵢ(R(κᵢ)) alone against d would under-check that queue, so a shared queue takes the summed form: while any copy is served, samples arrive on every stream, so the backlog is Σᵢ ηᵢ(R) with R the worst response over the copies, and it must fit d. R(κᵢ) bounds any sample's wait because the copies share a level and a rank, so each copy's response already includes every other copy's demand; a change that gave the copies distinct ranks, or kept a callback's own copies out of each other's interference, would shrink R without touching this check. The sum adds each stream's worst window separately, so it can over-count the joint window but never under-count it. A publisher outside the image has no copy: its samples fill the same queue and are not in the sum, as they are not in the single-queue form either (#7158). An overflow is a finding on every copy, up to Σᵢ ηᵢ(R) − d samples overwritten in a row; a copy with no R, a stream with no stated arrivals, or a stated stream no copy analyses is the gap `queue-depth`. The per-copy form never runs on a shared queue.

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

  λ's task states core k (S2.R6, S2.R7),  or the derivation places λ (S2.R13, section 9.15)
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

**Input.** M2 (groups, tasks, cores, NP), M3 (arrival models and hop delays), M5 (levels, priorities, thresholds, budgets), M6 (realization outcomes), C(κ) and D(κ). The RMW backend's own work: its tasks with their cost and period, or its polling cost per executor pass (the demands of its components, section 6.3; a gap until the RMW has a profile). The kernel's overheads, one per mechanism, from the board's timing profile when stated (RFC-0151 D9).

**Output M7.** For every callback with a deadline, a verdict: Meets(R), Misses(R) or Unanalysable(reason). For every chain with a latency requirement, a bound or the reason there is none. For every loss or miss requirement, a decision. Every verdict carries its evidence tag (P3).

**The scheduling model.** Callbacks are partitioned onto cores (S2), and each core is analysed alone. On one core, levels are scheduled by fixed priority with preemption between levels; inside a level, one worker runs callbacks to completion. That is fixed-priority scheduling with preemption thresholds (Wang and Saksena 1999): a callback runs at its level's priority, and once started it can be preempted only by a more urgent level.

**Rules.**

```
  κ on core c,  ρ(κ) analysable,  C(κ), D(κ) defined,  its level FIFO or fixed-priority,  P-group and P-lock hold
 ───────────────────────────────────────────────────────  [S7.R1]
  R(κ) = the worst response over every job of κ's level-i busy period, with:
         B(κ)    = max { C(κ') : NP(κ, κ'), κ' less urgent }               (S2 L2.3)
                 + B_lock(κ)                                               (the RMW library's locks, below)
                 ⊕ B_tail(κ)                                               (a less urgent level's pass tail, below)
         I_hp(t) = Σ_{κ' at a more urgent level on c} η_κ'(t) · C(κ')        (interference before start and after)
         I_eq    = the jobs of equal or more urgent rank released before κ's job starts   (run to completion)
         I_tr(t) = Σ_{backend task above κ's level} η_tr(t) · C_tr          (section 6.3; a gap until stated)
         I_os(t) = the kernel's overheads, each charged where it occurs     (below; a gap per term until stated)
         I_irq(t) = Σ_{interrupt source q on c} η_q(t) · C_q                (above every level; a gap until stated)
  examining every job of the busy period, not only the first                (non-preemptive work is not sustainable otherwise)
  no bound when the busy period cannot close: U > 1, or U = 1 with any B, J or carried-in job   (decided exactly, before iterating)

  κ served alone by a kernel server:  ρ(κ) = Served(Q, P),  realized Native,
  the server, as the periodic task (Q, P) with D = P, meets its deadline by S7.R1 against everything ahead of κ
 ───────────────────────────────────────────────────────  [S7.R2]
  R(κ) = 2(P − Q) + ⌈C(κ)/Q⌉ · P + J(κ)                                     (the server's worst supply delay, its service, its release jitter)
  and, to every other callback, κ is the periodic task (Q, P)

  κ served alone by the executor's cooperative server:  ρ(κ) = Served(Q, P),  realized Backfill,
  the server, as the periodic task (Q, P) with D = P, meets its deadline by S7.R1 against everything ahead of κ,
      its own level's more urgent work included                             (a cooperative server runs only when its worker picks it)
 ───────────────────────────────────────────────────────  [S7.R2b]
  to every other callback:  in any k periods κ consumes at most k·Q + C(κ)
      — the periodic task (Q, P) plus one carried-in job of C(κ)
  R(κ) ≤ ⌈C(κ)/Q⌉ · P + P + T(max(C(κ) − Q, 0)) + J(κ),  T(x) = x + I_hp(T(x)),  T(0) = 0
      (the budget back, the server's first Q units, the rest preempted only by more urgent levels)
  and κ's period stated with R(κ) ≤ T(κ), else Unanalysable      (the debt term covers one previous job)

  κ at a level dispatched by EDF (Native or Backfill deadline order)
 ───────────────────────────────────────────────────────  [S7.R3]
  R(κ) by non-preemptive EDF analysis of the level, inside the supply the more urgent levels leave;
  until implemented: Unanalysable("EDF level analysis not implemented")    (a FIFO bound is not sound under EDF)
  starting point: Bell, Teper, Günzel, Gill and Chen, arXiv 2512.16926 (2025), fixed-priority and EDF schedules for
  ROS 2 graphs on one processor; it needs an ordered event queue and newest-first delivery, which S7.R3 must check

  R(κ) computed
 ───────────────────────────────────────────────────────  [S7.R4]
  Meets(R) if R ≤ D(κ),  Misses(R) otherwise

  ρ(κ) Unanalysable,  or C(κ) undefined,  or P-lock fails without a bound on a pass,
  or an RMW lock that reaches κ's level and a less urgent level states no protocol,
  or κ, or a callback ahead of it or blocking it, waits mid-run with no bound,
  or an interrupt source on c states no rate
 ───────────────────────────────────────────────────────  [S7.R5]
  Unanalysable(the missing fact)                                           (never a bound from an absent number)

  the RMW library's locks stated:  each lock ℓ with its holders h (callbacks or backend tasks) and
      their longest critical sections cs_h(ℓ),  and its protocol: Ceiling or Inheritance
  ℓ reaches κ  ⇔  some holder of ℓ runs at κ's level or a more urgent one
  cs_lo(ℓ, κ) = max { cs_h(ℓ) : h at a less urgent LEVEL than κ }
  cs_h(ℓ) ≤ C(h) for every holder h whose C is stated               (else Unanalysable)
  each charged ℓ states nests(ℓ) = false, unless every lock on c is Ceiling
      (nests(ℓ) = true: Unanalysable;  unstated: the missing fact `rmw-locks`, no bound)
  o_hand = 2 · o_pre                              (the holder's resume, then the switch back to κ)
 ───────────────────────────────────────────────────────  [S7.R1-lock]
  B_lock(κ) =  (max { cs_lo(ℓ, κ) : ℓ reaches κ, Ceiling } + o_hand)  +  Σ { cs_lo(ℓ, κ) + o_hand : ℓ reaches κ, Inheritance }
      (the Ceiling term is 0 when no Ceiling lock is charged)
  the RMW library's locks not stated:  B_lock(κ) = 0 and the verdict carries the gap `rmw-locks`

  the levels L less urgent than κ's on c with at least one tail piece p (a tick of L's components; the parameter and
      lifecycle requests on the boot level, on every L while the boot level is not known),  C(p) at `[pieces."<node>".tick]`,
      `.parameters`, `.lifecycle` in the WCET profile,  hold(L) = C_chores + C_idle · n_srv(L) + C_check + n_check · C_react
      (the last two on the boot level only)
 ───────────────────────────────────────────────────────  [S7.R1-tail]
  per_piece with priority_handoff:   B_tail(κ) = max_L (max_p C(p) + hold(L)),  maxed with B(κ)'s first term
  whole_tail, or per_piece without:  B_tail(κ) = max_L (Σ_p C(p) + max { C(κ') : κ' at L } + hold(L)),  added to B(κ)
  no such L:  B_tail(κ) = 0;  the pass-tail behaviour unstated:  the missing fact `pass-tail-lock`;  a C(p), C_chores
  (`pass_chores_us`), C_idle (`idle_poll_us`), C_check (`monitor_check_us`) or, with n_check > 0, C_react unstated:
  a missing fact, never 0

  the levels L at or more urgent than κ's on c that run a pass,  a tick of component k on L with C(tick_k) at
      `[pieces."<k>".tick]`,  a request piece p on L with C(p) and each service s's min_interarrival T_s,
      W(L) = the callbacks of L  and  the requests to L's built-in services
 ───────────────────────────────────────────────────────  [S7.R1-load]
  I_tick(t) = Σ_{k on L} Σ_{κ' a callback of k} η_κ'(t) · C(tick_k)        (each at the period of κ', jitter J(κ') + R(κ'); no tick period exists)
  I_req(t)  = Σ_{p on L} Σ_{s of p} η(T_s, t) · C(p)
  I_wake(t) = Σ_{w in W(L)} η_w(t) · hold(L)                               (hold(L) as in S7.R1-tail, without a piece)
  all three in I_hp for L more urgent than κ's level, in I_eq for κ's own;
  a callback of k with no release:  the missing fact `release` for its tick;  a T_s unstated:  the missing fact `release`
  naming s;  R(κ') with no bound:  the missing fact `release` for its tick;  a wake that releases no member is
  P-wake's, charged by S7.R1; an executor that cannot name one refuses the verdict, listing every other missing fact under it

  the contract monitors' reaction hook,  C_react at `[hooks.reaction]` in the WCET profile,
  n_check = the supervised routes plus the hazards whose reaction states a safe state (every one that one check can fire),
  n_after(κ) = the supervised routes whose output a path κ runs publishes,  plus 1 when κ's sched task's deadline action
      is `fault` (with no fault handler known to be set, the deadline check calls the hook in its place)
 ───────────────────────────────────────────────────────  [S7.R1-react]
  C(κ) := C(κ) + n_after(κ) · C_react  wherever any rule reads C(κ);   n_check · C_react is in the boot level's hold(L)
  C_react unstated where n_check > 0 or n_after(κ) > 0:  the missing fact `execution-time` naming the hook, never 0

  κ' waits mid-run for at most S(κ') per job  (a synchronous call, a blocking read, socket I/O)
 ───────────────────────────────────────────────────────  [S7.R1-susp]
  every rule above reads C(κ') + S(κ') wherever it reads C(κ')             (suspension-oblivious)
  a callback whose waits are not stated:  S = 0 and every verdict on its core carries the gap `self-suspension`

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
  Misses(R) ⇒ S7.R8-wh where it applies, else not shown here; S8 looks for run-time enforcement
  (deadline_policy) or monitoring

  a miss requirement on a directly served κ (S7.R1),  R_1 … R_N of its level-i busy period,
  miss(q) = R_q > D,  κ waits no extra pass,  S3.R7 holds for κ,  a missed job runs to completion
 ───────────────────────────────────────────────────────  [S7.R8-wh]
  m̂(K) = max over every split of K consecutive jobs into  a busy period's last t jobs,  then busy
  periods from their first job  of  Σ per piece;   run = longest run of misses,  unbounded if miss(1)
  m̂(K) ≤ m and run ≤ c (each where stated)  ⇒  MeetsWeaklyHard(R, m̂, run): the requirement holds;
  otherwise Misses, naming the count against the tolerance

  a drop requirement on a subscription κ
 ───────────────────────────────────────────────────────  [S7.R9]
  holds by construction iff S3.R7 holds for κ and the backend profile bounds transport loss within the requirement;
  otherwise passed to S8

  every callback κ with a stated C(κ), and M the callbacks whose verdict holds (Meets, or MeetsWeaklyHard by S7.R8-wh)
 ───────────────────────────────────────────────────────  [S7.R10]
  C*(κ) = the largest C ≤ one hour such that, with C(κ) := C and every other C held, every member of M still holds
  (a Meets stays a Meets; a MeetsWeaklyHard stays one, or becomes a Meets);
  its headroom is C*(κ) − C(κ), and the member of M lost first above C*(κ) limits it;
  a headroom below a fifth of C(κ) is reported (NROS-0030, lint `rt-headroom`, a warning)

  an image, its callbacks K with S7 verdicts, its RMW's session set-up S and discovery Δ, its managed nodes' activation A
 ───────────────────────────────────────────────────────  [S7.R11]
  H_start = S + Δ + A + max over κ ∈ K (first(κ) + R(κ))     (A only when the image has a managed node)
  first(κ) = the earliest κ can be released once the session is up: a timer's period T(κ), an input-released κ 0;
  every verdict holds for the jobs released at or after the session is up, and covers every callback by H_start;
  K excludes a callback that runs once (S1.R9: it has no verdict by design);
  S, Δ or A unstated is the gap `startup`; an R(κ) that is not a met hard deadline, or no verdict, leaves H_start
  unbounded, naming κ

  a contract mode m the image may switch into, its sched tasks' spin periods P, K_old and K_new the callbacks before
  and after the switch, K_run the callbacks that may be running at the request
 ───────────────────────────────────────────────────────  [S7.R12]
  H(→ m) = L_sw + max over κ ∈ K_run R(κ) + max(max over κ ∈ K_old R(κ), max over κ ∈ K_new (first(κ) + R(κ))),
  L_sw = max P;
  until each mode is analysed alone (RFC-0151 D16), K_old = K_new = K_run = every callback record and R is the union
  analysis; a callback that runs once is in none of them (S1.R9); a sched task with no period is the gap `mode-change`
```

S7.R2b is the bound the executor's server enforces. A cooperative server cannot stop a callback mid-run, so a dispatch may cost more than the budget left; the server records the excess as debt and repays it from later refills before it restores any budget, and a refill credits every period that has passed. A dispatch starts only while budget remains, so over any k periods the total can exceed k·Q by at most the one callback that crossed the budget: that is the C(κ) term. κ's own bound waits out a previous job's debt (at most ⌈C(κ)/Q⌉ periods of repayment, after up to one period to the next refill) and then runs C(κ). Before the debt rule an overrun was forgiven at the next refill, and no bound of this shape held: an 80 ms callback on a 2 ms per 10 ms server ran on every release.

The bound counts the server's supply once (#6290). Release κ's job at the later of its arrival and the refill that makes the budget positive again. Only κ's previous job can have crossed the budget, so the debt at arrival is below C(κ), and the budget is positive after at most ⌈C(κ)/Q⌉ refills, the first within P: that is the first term. From that release the server, checked as a sporadic task (Q, P) with D = P and no jitter by the busy-period analysis of S7.R1, receives Q units within P against everything ahead of κ (B(κ), the extra pass, κ's own level, the more urgent levels). It runs nothing but κ, so κ has its first min(C(κ), Q) units by then. κ is cooperative, so once started no member of its level runs until it ends, and the remaining C(κ) − Q units are preempted only by more urgent levels: T(C(κ) − Q). T(0) is 0, not the carry-in a fixed point would start from, so a κ within its budget is bounded by 2P + J(κ). The budget gates only the start, so a refill that leaves less than Q never enters κ's timeline. The debt term covers one previous job, so κ needs a stated period no shorter than its bound. A κ whose period is below its bound can arrive before that debt is repaid, and a κ whose release is not stated can queue jobs behind each other; either is refused (Unanalysable) until the busy-period form exists, while its load on other callbacks is still charged. The previous form, P + ⌈C(κ)/Q⌉·P + C(κ) + B(κ) with more urgent interference over the whole window, was sound but counted that interference twice, and is never tighter: its extra P is what absorbed the start delay that the second term now states.

S7.R8-wh is a deadline that tolerates misses (#6458): the contract's `miss: { tolerate: "m / K", consecutive: c }` on the path that states κ's D, at most m misses in any K consecutive jobs and at most c in a row (weakly-hard constraints, Bernat, Burns and Llamosí 2001). Counting misses over K jobs cannot take the synchronous critical instant as the only bad case: Sun and Di Natale (2017) showed the worst window need not start there. So the rule bounds every job by its index and never assumes a job meets unless its own bound shows it. R_q bounds the q-th job of EVERY level-i busy period, not only the synchronous one: a busy period starts from an idle level with at most one blocking job at its start, its q-th job is released no earlier than (q − 1)T − J after the start, and the synchronous arrangement maximises the work ahead of that job (Davis, Burns, Bril and Lukkien 2007). Busy periods are independent: at the idle instant that starts one, κ has no pending job and its queue is empty, so nothing from an earlier busy period reaches it. A κ that waits for the rest of a pass keeps this, although that pass can straddle the idle instant, because the wait is in R_q of every job, the first included (#7428). One thing could link them, and the rule excludes it: a queue that can overwrite (S3.R7 fails: a lost sample is not a job, so the count does not see it). A missed job runs to completion (`deadline_policy` absent or `continue`); `skip_next` and `abort` drop work the count does not see, so their D stays hard. Any K consecutive jobs are the last t jobs of one busy period (t may be 0), then busy periods from their first job, the last perhaps cut short; a window inside one busy period is the tail of a shorter one. Each piece is bounded by its per-index misses and every split is tried, a dynamic programme in O(K · min(K, N)), K at most 4 096. If κ's first job can miss, busy periods of one job each can repeat, so the run is unbounded and any K jobs can all miss. A run of misses otherwise cannot cross a busy period's start, whose first job meets. The tolerance is taken only from the one carried path that states D; with several stated deadlines, D is hard. A served κ (S7.R2, S7.R2b) is out of scope: its debt and carried-in job link busy periods, so it stays with S8. MeetsWeaklyHard is its own outcome, never Meets: a met requirement, so placement admits it and no lint table can lower it, but some jobs miss.

S7.R1-lock is the blocking the RMW library's own locks add (#6303). P-lock covers the executor's lock only; a session mutex in zenoh-pico or an internal lock in Cyclone DDS is taken by callbacks and by the backend's tasks at different levels, and a less urgent holder can block κ. Under a ceiling protocol (immediate or original priority ceiling, or the stack resource policy for run-to-completion work, Baker 1991) a job is blocked at most once in all, by one less urgent critical section of a lock whose ceiling reaches its priority (Sha, Rajkumar and Lehoczky 1990): the max term. Under priority inheritance it is blocked at most once per lock it can be blocked through, by that lock's longest less urgent section (Sha et al. 1990): the sum. "Reaches" is the ceiling condition for both: a lock no holder at κ's level or above takes has a ceiling below κ, so it never blocks κ directly, and under inheritance never pushes a holder above κ. Only less urgent LEVELS count: a less urgent member of κ's own level is already a whole blocking job in B(κ), and its critical section is inside its C. B_lock is added to the run-to-completion term rather than maxed with it, because a plain RMW mutex is not realized by the stack resource policy, so a less urgent level can hold the lock while a less urgent member of κ's level has started. Each charged section also carries its hand-off's kernel cost, o_hand = 2 · o_pre (#6883, found by the D13 simulator): κ preempted the holder inside its section and then blocked on the lock, so inside R(κ) the holder resumes (a decision, a switch, its CRPD) and, at the release, κ is switched back to and reloads what the section evicted (a decision, a switch, its CRPD). No other term charges them: κ's own release, decision and switch are its o_job, and a preemption by a more urgent job is that job's o_pre. They are also processor time inside the window of every level less urgent than κ, the holder's included, so κ's interference there carries them as well: each job of κ adds o_hand once per lock it can block through under inheritance or with no stated protocol, and once in all for its Ceiling locks, the count its own B_lock charges (#6942, found by the D13 simulator's long search). Under the original ceiling a job can preempt a holder inside its section and then block, as under inheritance, so the one Ceiling section carries o_hand too; under an immediate ceiling it cannot, and the same o_hand covers, with margin, the extra decision the release of the lock makes. An unstated term of o_pre is the gap `kernel-overhead`, as everywhere. A holder's critical section is part of its execution, so a stated cs_h(ℓ) above that holder's stated C is a contradiction (one of the two facts is wrong) and Unanalysable; a class of holders (every callback, or a backend task's streams) states one section for every member, so each member's is cut to its own C instead. The sum and the max charge each lock's own sections, which assumes sections do not nest (#6884, found by the D13 simulator): if a holder of ℓ takes another lock ℓ' while it holds ℓ, κ waits on ℓ for a holder that waits on ℓ' for a third, and ℓ' need never reach κ, so its section is in no term. So each lock states `nests`, whether a holder takes another RMW lock while holding it, and B_lock charges a lock only under `nests = false`. Stated nesting is Unanalysable, since no transitive rule exists yet; an unstated premise is the missing fact `rmw-locks`. A ceiling protocol never lets a job wait inside a section (Sha, Rajkumar and Lehoczky 1990), so on a core whose every lock is Ceiling the chain cannot form and the premise is not needed, provided a holder's stated section includes the sections it nests; a mix needs it, since a Ceiling holder can wait on an Inheritance lock inside its section. A lock with no stated protocol (a plain mutex) allows inversion with no bound, so the verdict is Unanalysable (S7.R5). Unstated locks leave B_lock out and the verdict carries the gap `rmw-locks`: on a plain image a Meets with a gap is not a guarantee, and a safety image holds the gap to deny. A lock whose critical section contains a socket write (`io`, #6456) bounds nothing, since the network decides how long the write lasts: the verdict of every holder (its own C rests on it) and of every callback it can block through a less urgent level is Unanalysable with the gap `rmw-lock-io`. Placement does not refuse a core over that verdict, which every core would give alike, and reports a core it accepted with no bounded verdict. A board can bound such a lock by stating what a write does there (`[timing.profiles.<p>.rmw.<backend>.write]`, RFC-0151 D18, #6767): a write that never waits on the socket (`blocks = false`), what it does with a full buffer (`full_buffer`), and its longest section `c_us` with its evidence. Stated in full, the lock is an ordinary one: each holder's section is `c_us`, cut to its own C, at the weaker of the lock's and the write's evidence, and B_lock charges it by the rules above. A `dropped` write is a transport loss, judged by S7.R9's clause and no other budget. A `deferred` write waits in a bounded queue of `queue` writes until the link drains the buffer and the retry holder, a backend task, sends it, taking the lock once more for another section of `c_us`. Its residence is

  W_defer = deferral_us + R(retry holder),

where `deferral_us` is a stated assumption about the link and R(retry holder) is analysed. W_defer widens the next hop's jitter, adds a term to every route through the hop, and sizes the queue: Σ over every write w the image makes, one per (path, topic), of the releases in the closed window [0, W_defer] (⌊(W_defer + J)/T⌋ + 1), plus each part of each backend task: a periodic one once per period, a per-message one once per message of each message-driven callback, ≤ `queue`; a backend part released by nothing stated leaves the queue unbounded, else a write can find the queue full and is dropped, as above. A retry holder with no bound leaves W_defer with none.

S7.R1-tail is the blocking a less urgent level's pass tail adds (#6820). The executor runs each level's tail pieces after its callbacks, and the lock is a plain mutex with no priority handoff unless the port states one. So the bound follows the one fact the executor states about its tail, never a version guess. Held whole, a more urgent waiter waits for every piece of one pass, the callback the level had in progress, and the hold's own work: that sum is added to the run-to-completion term, as B_lock is. Released per piece, one hold is one piece and the hold's own work, so the piece joins the max C(κ') term, but only when the release hands the lock to the most urgent waiter: a single-core kernel that wakes the highest-priority waiter and preempts at the unlock, or a priority-ordered mutex that never lets the releaser barge. That handoff is a per-port fact with a test, `SchedCaps::same_core_lock_handoff`, and it holds only for a waiter on the holder's core, so the analysis applies it only to an image on one core. Without it the releaser can take the lock back before the waiter runs, so the waiter can wait through every piece, and the tail is charged as if held whole. An unstated handoff is none. The hold's own work is board-measured runtime code, in the timing profile beside the kernel's overheads: the chores once per hold (timer overrun, jitter, stack and liveness checks, queued reports; they exclude the monitor check), stated as a line over the executor's shape, `[pass_chores]` with `base_ns`, `per_entry_ns`, `per_slot_ns` and the `measured_entries` / `measured_capacity` it was measured at, because those checks walk every entry and part of the pass scales with the executor's capacity (#7802): the analysis charges `base + per_entry × entries + per_slot × capacity` for the image's own executor, each coefficient an upper bound on every sample, and an executor larger than the measured shape is `unbounded` with the gap `pass-chores-shape`, never extrapolated (a bare `pass_chores_us` is the line's base measured at no shape), `idle_poll_us` once per service server the level polls (n_srv: the parameter and lifecycle services of the nodes it serves them for, counted as the executor's pools are sized), and `monitor_check_us` on the boot level, the same number the realized FTTI check reads. Application code also runs in every pass under the lock, and no timing profile measures it (#7140). A wake source's next-deadline function is called on every pass: a board's is part of its measured `pass_chores_us`, but one the component's own code registers is measured by nobody, so the metadata probe reports it (`registers_wake_source`) and every level of its core is a `pass-facts` gap. An application's trigger runs at the head of every pass too, and is reported as a narrow trigger (`narrow_trigger`), which also leaves every level of its core a `pass-facts` gap. A piece's C is the user's, stated in the WCET profile as a callback's is, but in its own table keyed by node and kind (`[pieces."<node>".tick]`, `.parameters`, `.lifecycle`), never under a boundary key: a boundary is `<node>/<path>` and a path may be named anything, `tick` included, so a piece keyed there could not be told from a path. A piece nobody observed absent counts as present: parameter services are on by default, and no source yet reports a component without a `tick` or a node without lifecycle services. The executor states its pass-tail behaviour (`nros_node::executor::pass_tail`), and the metadata probe carries it to the analysis as `executor.pass_tail`. An image built with `executor.measure_whole_tail` holds the lock whole for measurement, which the probe does not see, so the analysis refuses to bound any callback a tail on its cores can block. An image whose probe states nothing leaves every callback with a less urgent level on its core unbounded, with the missing fact `pass-tail-lock`. A tail piece is also a job of its level, so it loads its own level and every less urgent one (S7.R1-load below).

S7.R1-load is the load the pass's own work puts on κ's level and on less urgent levels (#6820 R3), under the user's direction that every wake has a named source and no level has an idle cadence. A component ticks exactly once at the end of a pass in which one of its own callbacks ran, and at no other time; there is no tick period, and a periodic need is an ordinary timer callback, which then releases the tick like any other. A component runs as one node, so its callbacks are its node's. So a tick is charged once per release of each of its component's callbacks, at that callback's period: several callbacks in one pass give one tick, so this is an upper bound. A tick runs in the same hold straight after its callback, with no dispatch point between, so it is part of that callback's job (C + C_tick), charged at the callback's own release with no jitter of its own: it delays the callback's later jobs and every other callback the job does, and never the job that released it (#6820). So the callback's job q starts after q·(C + C_tick) of its own earlier jobs, and its R holds no tick of its own. Charging the tick at the callback's completion, J + R, with R from the round before, made a callback's response a term of its own: the bound ratcheted on every round and never settled. The tick rides its callback's job, which already pays the job's overheads, and a callback whose release is unstated or served by a budget leaves the tick's release a missing `release`. A set-parameter or lifecycle request is sporadic in its service's `min_interarrival` in the contract (`srv_endpoints."<node>/<service>"`), one stream per built-in service; unstated, the missing fact `release` names each service. The pass's own work, hold(L) without its piece, runs once per wake of L. A wake that releases a member rides that release: it is charged once per release of each of L's callbacks and each request to a built-in service L serves, each at its own rate. The work a callback's release costs is part of that callback's job, charged at the callback's own release, and where it runs in the pass decides which of the callback's own jobs it delays (#7796). The chores and idle polls run at the end of the pass, in the same hold straight after the callback, so, as for the tick, they never delay the job that released them, only that callback's later jobs and the other callbacks the job does. The monitor check and the reaction-hook calls it makes run at the head of the pass, after the wait returns and before the scan for ready work, so every job of the callback waits for the head of the pass its own release wakes: that part is in the job's own cost, C + C_check + C_react. The check's own task is that head, so it never waits for itself. A request keeps its own release. Pass work queued and dispatched apart from its callback, so that other work can run between them, would be a released item of its own, seen by the other callbacks with J = R − R_best of its releaser and by its releaser's later jobs as their own queued demand; the executor runs none. A wake that releases no member is a named source the executor states under **P-wake** (above), and the turn passes those sources run are charged by S7.R1 as jobs of their own, so the two terms never count one wake twice. An executor that states no sources leaves only the second term out. An executor that cannot name a wake refuses every verdict on its core (P-wake, above), and the refusal does not hide what the user can supply: the verdict still reads every other fact and lists each missing one under the refusal ("also missing: …") and among its gaps, so a piece's C, `pass_chores_us` or the pass-tail behaviour is named while the refusal stands.

S7.R1-react is the contract monitors' reaction hook (#6820 R6, closing #6714). The hook is application code the executor calls under its hold, with no release between calls, from two places. At the head of the boot level's pass, the monitor check calls it once for each hazard it detects whose reaction states a safe state, and once for each supervised route past its deadline. After a callback, the route judging calls it once for each supervised route whose output that callback published past its deadline, and the deadline check (`check_deadline_miss`) calls it once when the callback's sched context, whose action is `fault`, missed its deadline and no fault handler is set. The action is the sched task's `deadline_policy` as the contract states it (or as the task table authors it where the contract abstains), and the sched task is the one the callback's node is bound to; a node with any group bound to a `fault` task has every callback counted, since group membership is a fact of its code. Whether a fault handler is set is not in the model (`set_fault_handler` is called by the application's own code, never by a generated entry), so the call is counted as made. A reaction runs exactly when a fault is happening, when the bound matters most, so "normally zero" is no bound: every call one check can make is charged as made, n_check and n_after(κ) read from the model's monitor rows. This supersedes #6714's "at most once per monitor pass", which the executor contradicts: its hazard check (`check_hazard` per row, in `run_contract_monitors`) and `route_overdue` each call the hook in a loop over their rows. The head-of-pass calls lengthen the boot level's hold, so they join hold(L) beside C_check on both arms of S7.R1-tail. The calls after a callback lengthen that callback's own hold, so they are in its C: its own response, the blocking it causes as the job in progress, and its interference. The hook belongs to an executor, not a node, and a generated entry installs one application function on every executor that holds the monitor tables, so its cost is one entry of the WCET profile, `[hooks.reaction]` (RFC-0078's amendment). The analysis does not yet know which executor holds the tables, so n_check is charged in the boot level's hold of every core, the safe direction. The check's own response (S8.R5r's R_mon) does not include the hook, which runs after the detection.

S7.R1-susp is the treatment of a callback that waits in the middle of its run (#6302). A wait breaks the critical-instant argument the classic analysis rests on: a more urgent callback that suspends can release its computation later than its arrival, bunching interference, and a large part of the published analyses that tried to account for this precisely were shown to be flawed (Chen, Nelissen et al., "Many Suspensions, Many Problems: A Review of Self-Suspending Tasks in Real-Time Systems", Real-Time Systems 55(1):144–207, 2019, doi:10.1007/s11241-018-9316-9). The safe default is suspension-oblivious: each wait is counted as computation, in κ's own demand, in its interference on less urgent work and in the blocking job it costs a more urgent member of its level. A suspension converted to computation removes the self-suspending behaviour the critical instant fails for, so the analysis of the converted taskset is the classic one, and it bounds the original because the converted job occupies the processor at least as long as the original occupies it or waits (the suspension-oblivious analysis, which the review confirms as safe). It is pessimistic: the processor is free during a wait. A tighter analysis (jitter-based or segmented) is adopted only where the review confirms it, and only under the conditions it states for it; until those conditions are stated per callback, the oblivious treatment is the rule. A wait with no bound leaves no bound wherever its callback reaches: Unanalysable, with the dim `self-suspension`. An unstated wait is a gap of the same dim: on a plain image a Meets with it is not a guarantee, and a safety image holds it to deny.

I_irq is interrupt interference (#6301). An interrupt handler runs above every scheduled level, so standard response-time analysis treats each source as top-priority sporadic work with its own C and minimum inter-arrival (Audsley, Burns et al. 1993; Davis 2014). It enters before κ starts and while it runs, at every level, and through the server checks of S7.R2 and S7.R2b, which use the same interference sets. A handler is not a scheduled release: it is charged its entry and exit, not a release, a decision or a switch (I_os, below). On a networked board a receive interrupt's rate follows the traffic on the wire, not the callbacks' releases, so a source must state its rate or the rule that derives it (from the hop's arrival curve). A source with no rate leaves no bound for any callback on its core: Unanalysable, dim `interrupts`. A board that states no sources at all leaves I_irq out, and every verdict carries the gap `interrupts`: on a plain image a Meets with it is not a guarantee, and a safety image holds it to deny.

The tick in J (#6305). A kernel releases a timer callback at a tick: a release that falls due between two ticks is made ready at the next one. With tick period P_tick, a timer κ with stated jitter J(κ) is therefore analysed with J(κ) + P_tick wherever J appears: in η of the work it interferes with, and in its own bound, which is measured from the nominal release. The argument: the release is late by less than one tick, never early (the kernel does not run a timer before its expiry), so every release lies in [a, a + J(κ) + P_tick) for its nominal time a, which is the jitter model the equations assume. A release made by an input (a subscription, a service, an action) is the input's arrival, not the timer's, and is not widened. P_tick is a fact of the board's timing profile (`tick_us`, RFC-0151 D9 and Q5). A board that states none leaves the rounding out, and every verdict on a core with a timer carries the gap `tick`: never Unanalysable (RFC-0151 D8), because the term is bounded by a fact the board can state, and a safety image holds the gap to deny. A tickless kernel states its timer's resolution as `tick_us`: a release is then late by less than one step of it, so the same argument holds.

The kernel's overheads in I_os (#6328). One number per release cannot be checked against a measurement, and it hides which mechanism costs what, so a board's timing profile states each overhead separately (RFC-0151 D9) and the bound charges each where it occurs. Every job counted in R(κ) — κ's own, each interferer's, the blocking job, a member of an extra pass, a backend task's, a server's period — is made ready once, costs one scheduling decision, and is switched to at most once to start: o_job = o_rel + o_sched + o_cs. A preemption happens only when a job at a more urgent level (or a backend task above κ) becomes ready while a less urgent job runs, and each such job causes at most one, since a preemption by an even more urgent job is that job's. Its switch in is in its o_job; on completion it costs one more decision, the switch back, and the cache-related preemption delay of the job it preempted, so each job of a more urgent level is charged o_pre = o_sched + o_cs + o_crpd beside o_job. A job of κ's own level runs to completion ahead of κ and never preempts it, so it is charged o_job only. An interrupt preempts without a context switch and costs its entry and exit, o_irq, beside its C_q; a release it makes is charged to the job it releases. The tick handler is an interrupt at the tick period: C = o_tick + o_irq every P_tick, above every level. A profile that states o_tick and no P_tick cannot place it, so it is left out and every verdict on the core carries the gap `tick` (#6894); a kernel with no periodic tick interrupt states o_tick = 0, and nothing is charged. o_crpd is a stated bound on any one preemption's reload; which cache lines a preemption evicts is not analysed here (#6306), and a core without caches states 0. The inter-processor interrupt is recorded and not charged, because charging it needs the releases that cross cores (#6307): on a core of a multi-core image it is the gap `kernel-overhead`. Each term the profile does not state is left out and named in the gap `kernel-overhead`, never Unanalysable (RFC-0151 D8). A measured term holds only under the conditions of the run that measured it, so a verdict that charges one names that run.

History (2026-12-11): S7.R2 and S7.R2b gained the premise that the server itself is schedulable, and J(κ) in the bound; the extra pass (below) moved into the start of the job. A review of the first implementation found that each omission admitted a response time that was not a bound.

S7.R6 is the line between this document and rlm. rlm owns the composition of a chain: how reaction time and data age add up over input-triggered and timer-triggered steps (for timer boundaries the standard result is a period plus a response time per step: Davare et al. 2007; Dürr et al. 2019). nano-ros supplies only the per-step facts, measured on the RTOS. Becker et al. 2016 give the same terms for data age. Günzel, Teper, Chen, von der Brüggen and Chen (ECRTS 2023) prove the maximum reaction time and the maximum data age of a cause-effect chain equal under almost any scheduler, so rlm computes one and reports it as both; their compositional analysis of unsynchronised distributed chains (ACM TECS 22(4), 2023) is the reference for chains across images whose clocks are not synchronised (#6308). A step that crosses images contributes one more per-step fact, the clock offset ε between the clock that wrote a stamp and the one that reads it, which nano-ros records per stamped crossing on the realized level (RFC-0151 L4, `Rir.clock_offsets`) by the rule of S8.R5r's ε: zero only for a stamp provably this image's own epoch clock, otherwise the largest bound the image's networks state, and a gap while any states none. A chain bound that compares stamps across a crossing adds ε as jitter at that crossing. With no ε stated, the default is not zero: it is Günzel's compositional analysis, which bounds the chain without assuming synchronised clocks, and a chain bound that needs a stamp comparison across the crossing is Unanalysable. The verdict on a chain is S7.R6's, so it is rlm's, and is not written here. RFC-0154 writes it: the per-step facts this rule hands up (its D2), merges analysed per input route from the contract (D3), the facts each kind of source needs (D4), the composition and its certificate (D5, D8), and coupling between chains (D6).

**Executor read points.** A message that arrives just after a level's worker has collected its ready work may wait for the next collection (Casini et al. 2019; Tang et al. 2020). W4 confirmed the nano-ros semantics in the executor (#6055). Under the defaults (direct semantics, trigger "any"), the worker re-picks after each callback, so an attributed arrival joins the pass it arrives in, and no extra pass is added. A release waits for the rest of the running pass when it cannot join it (#7428):
- a timer, and a guard condition: the worker looks at them once, at the front of a pass, whatever their rank;
- work that runs only at the front of a pass: the session drain and the contract-monitor check. In caller mode the drain delivers the boot level's messages, so its callbacks wait too;
- an XRCE or uORB slot, unless `reprobe_each_callback` is on (default off);
- logical-execution-time semantics, or a narrow trigger;
- a slot already run in this pass (each entry runs at most once per pass);
- a gated slot (a sporadic budget, or a time-triggered window).

S7.R1 decides this per callback from those facts, and adds the pass only where one applies. It decides the slot already run from the numbers: with E(κ) the most time from κ's release to the end of the pass that runs it (the blocking from outside its level, the tail of the pass before, every member once, its own tail, and the more urgent levels' releases by then), κ cannot be released again in that pass when E(κ) ≤ T − J, and otherwise it is taken to wait. For a κ that waits, the level is counted by passes and not by rank. Before its job q (from 0) of a run of queued jobs, q + 1 passes end, each with every other member and the tail at most once, and in the pass that runs it the members ahead of it run at most once more. The wait is charged per job, not once per busy period. **This count is not proved** (#7475). It is measured from the start of the busy period, and in that window a member can start once in every pass before κ's release, which q + 1 does not count: a simulation found q + 3. rlm proves a larger count, each member at most once more than the competing jobs released in the busy period, so rlm's check can find a bound from this rule `not_shown` without its being wrong. No simulated response has exceeded the bound so far; a counterexample would make this rule unsound. A member also runs no more than its own releases allow in that window, by its own response bound (the workload bound of Bertogna and Cirinei 2007). All of it is work before κ's job starts, so more urgent levels preempt it; added after the response time, it would miss that preemption. A callback behind a kernel server that waits a pass has no rule yet, and is unanalysable (S7.R5).

**Session drain.** Who reads the RMW sessions is a fact of the backend's build, stated by its `[[rmw.realtime.rx]]` server row: a task of its own (zenoh in thread mode, its `zpico_exec`), or the executor's caller (zenoh in caller mode: ThreadX, bare metal over smoltcp or serial; XRCE). In caller mode only the boot worker drives the sessions, in a drain at the front of its pass, and the boot worker is the least urgent level's. So a message for a callback of another level reaches it only after that drain: its arrival gains the drain's response as release jitter, `J + R_drain`, where `R_drain` is the boot level's worst response to one drain job (cost `C_drain`, the board's drive cost of one release: reading one link frame of at most one MTU from one session, with the session timers then due; it runs at the front of a pass, so it waits for the rest of the boot pass its frame arrives in). This is not the extra pass above, which waits on κ's own level. `R_drain` depends on the load of the levels it feeds, so it is iterated with the arrivals to their joint fixed point, as a publisher's `J + R` is (RFC-0154 D7). A callback on the boot level is dispatched in the pass that drains its message, so it waits for the rest of the pass the message arrives in and no more, and a sample published inside the image is delivered in the publish call, not through the session; neither gains the term. The drain is also load on its executor. It is one more job of the boot level at that level's most urgent rank, released once per link frame of any session the executor drives. Counting releases by the inputs it feeds would miss every frame no fed callback waits for (the boot level's own messages, keepalives, declarations), so a plan drains whenever any of its callbacks takes a session's message, on any level, and the drain's least release distance is `floor(1 / Σ 1/g_s)` over each session's least frame distance `g_s = floor(wire_bytes(smallest frame) × 1e6 / byte_rate)` of the link its locator uses (`[net.<name>]`), a rate that errs high. A session whose link states no bandwidth or MTU, or an image whose sessions are not known, leaves the drain's rate a `wake-rate` gap. So each boot-level callback is charged `C_drain` once per drain release in its window (interference, at the drain's rate). It runs under the executor's hold, so a callback of a more urgent level on that executor can wait for one drain already started: `C_drain` is a blocking candidate beside the less urgent jobs it cannot preempt, and B(κ) takes the largest. One helper charges both terms, and the drain's own response is analysed over the same task set. The mode is resolved by the build road, never assumed. The road reads the backend's rx server rows with the image's platform port (`platform.<port>`, from its board's descriptor; no board, the host's) and its knobs through the one ladder (the environment, then the image's rows over its board's `[knobs]`, then the registry default), and the backend comes from the image's RMW. A task row whose condition holds with every fact stated gives task mode; anything else is caller mode, with `C_drain` from the board's stated drive cost (`zenoh.drive_io_cost`, `xrce.drive_io_cost`). No board states that cost yet, so every caller-mode image is analysed with it unstated. Placement's per-core trial charges no drain (neither term, nor the jitter), because both need the image's fixed point; it is optimistic there, and the fixed point's verdicts are the image's. An unstated mode is caller mode, the sound direction, and an unstated `C_drain` leaves every callback the drain feeds, and every callback it is charged to as load, without a bound, naming the board fact (#6852). RFC-0155 (#6848) will make the drain an explicitly placed transport item; the term then shrinks to that placement's drain response, and is gone for a consumer that drives its own session.

**Session reconnect** (#7203). In caller mode a session reopens a lost link inside the drain too, so the reopen is a second job of the boot level at its most urgent rank, beside the drain: a sporadic one, `C_reconnect` one attempt and `T_reconnect` its re-arm. Each boot-level callback is charged it as interference, and a callback of a more urgent level on that executor can wait for one attempt already started, so `C_reconnect` is one more blocking candidate and B(κ) takes the largest, never the sum with `C_drain`. Nothing states when a link is lost, so it is charged in every mode; an outage as a mode of its own would come under RFC-0151's mode-change rules, only if someone needs the slack. The backend states the job in `[rmw.realtime.reconnect]`: `attempt`, the bound of one attempt's wait derived from the build's own knobs, never a free number; `overhead`, the board fact for the rest of an attempt (the connect, a failed attempt's teardown, a good one's replay); `rearm`, the least time between two attempts. zenoh's attempt is two socket timeouts: the pinned fork makes one attempt per wake where the caller drives its executor (`Z_REOPEN_SINGLE_ATTEMPT`), its connect and handshake share a budget of one socket timeout, and the handshake gives up after at most one more receive already started. The next attempt is armed a second after one ends, so 1000 ms is a safe minimum inter-arrival. `zpico.c` refuses a build whose zenoh-pico lacks that patch or sets the budget apart from the socket timeout, so the row cannot claim a bound the image does not have. Measured on Linux: 143–148 ms per attempt against a peer that accepts and never answers, at a 100 ms socket timeout; before the patch one spin held the whole 10 s connect budget. A backend whose drive never reopens a session states `never` (XRCE: the application re-opens a lost Agent session outside the drain), and a build whose reconnect switch is off is charged nothing. A caller-mode image whose backend states no row, or whose board states no `<backend>.reconnect_overhead` (`[timing.profiles.<p>.rmw.<backend>] reconnect_overhead_us`), is a `session-reconnect` premise gap, which an analysable image refuses. A deadline that cannot sit beside one attempt wants the session drive on a worker or level of its own; a budget below what an attempt costs does not shorten the attempt.

S7.R10 is the sensitivity of the verdicts to each execution time (#6310), the number industrial timing tools report beside a schedule. Most execution times are `declared` (section 6.7), so a Meets says little to a reviewer until it says how close it is. C*(κ) is found by binary search over the analysis: grow C(κ) by doubling steps until some member of M is lost, then bisect. The search returns the largest such C because the bound is monotone in every C (L7.5), so the set of C that keeps M is an interval starting at C(κ). Callbacks that miss or are unanalysable are not in M, because a larger C cannot make them hold. A Meets that degrades to a MeetsWeaklyHard has lost its hard guarantee, so it counts as lost; a met miss requirement is kept as one, and it is lost when its misses in some window exceed what it tolerates, which only grow with C by L7.5. A headroom is not a verdict: it changes no outcome, refuses nothing and is reported on accepted placements only. The fifth is a reviewer's threshold, not a soundness one: a hand-stated execution time is routinely wrong by more, and a tool-bounded one can be judged by its own evidence level beside it.

S7.R11 and S7.R12 say when the guarantee begins (#6309). Every verdict above is steady-state: it holds for a fixed task set with its sessions up. The response-time argument (L7.1) is about the jobs released after some point, and its worst case is a critical instant at any time, so it needs no history beyond the start of the busy period: from the moment the task set is fixed and running, the bounds hold for every release. What is not covered is before that. Until the RMW's session is open and its peers discovered, messages are lost or late, and a managed node does nothing until it is activated. S, Δ and A are facts nobody but the backend and the image can state: S and Δ in the backend's descriptor (`[rmw.realtime.startup]`), A in `system.toml` (`[image.<id>.startup] lifecycle_activation_us`). Industrial practice states this time rather than analysing it (the scope of a guarantee, not part of it), and so does S7.R11: by H_start every callback has had its first covered job complete, since a timer first fires one period after it is created and an input-released callback can be released as soon as the session is up. first(κ) is the earliest release, not the latest: an input-released callback's first input depends on its peer, and the guarantee covers it from whenever that comes. S7.R12 is the same question for a mode change. An executor enters a requested mode at its next spin. A spin starts only after the callback running at the request returns, which takes at most its R, and then within the longest spin period, so the switch takes at most L_sw plus the largest R of a callback that can be running. Old-mode work already released is still bounded by its response time and drains within it, and new-mode work is covered from its first release, so the new mode's verdicts hold for releases after the switch and every callback is covered by H(→ m). Every maximum is over every callback record, not the old or new mode's own: the analysis of the union of every mode's callbacks bounds each mode's (it charges each with every other mode's work), so using it for the running callback, the drain and the new mode is sound, and pessimistic until RFC-0151 D16 analyses each mode alone (#6599). An unstated fact is a gap of its own dimension. Whether a safety image stops on it, or reports the horizon as the scope of every verdict, is RFC-0151 Q8's reading and the user's call; until then it is a premise, as Q8 is written.

**Totality.** Every callback with a deadline reaches exactly one of S7.R1, S7.R2, S7.R2b, S7.R3 or S7.R5, then S7.R4 if a bound was computed. Every chain reaches S7.R6 or S7.R7. Every miss and drop requirement reaches S7.R8 or S7.R9. Every callback with a stated C reaches S7.R10. Every image reaches S7.R11, and every contract mode it may switch into reaches S7.R12.

**Lemmas.**
- **L7.1 Per-callback soundness.** Under A1 to A3, P-group, P-lock and L3.1, every job of κ completes within R(κ) of its release. Preemption-threshold analysis (Wang and Saksena 1999) with the full busy period (Davis, Burns, Bril and Lukkien 2007, who showed the first-job-only analysis of non-preemptive work is optimistic); the periodic resource model for served callbacks (Shin and Lee 2003); ROS 2 executor processing windows (Casini et al. 2019).
- **L7.2 Sustainability.** If a real execution time is shorter than C, or a real inter-arrival longer than T, no response time exceeds the bound (Baruah and Burns 2006). This is why the analysis needs every job of the busy period: with the first job only, non-preemptive work is not sustainable.
- **L7.3 No bound from an absent number.** Every verdict that states a bound computed it from stated facts only. A missing C, release, δ or kernel overhead makes the verdict unanalysable or tags the bound with the gap. It never enters as zero.
- **L7.5 Monotone in C.** Raising one C never lowers any bound. Every term of S7.R1 and S7.R2 to S7.R2b (κ's own run, the releases counted before and after κ starts, the blocking job, the extra pass, a server's carried-in job and repayment) is non-decreasing in every C, a larger C never shortens a busy period or the window a fixed point settles in, and so the least fixed point is non-decreasing too. A Meets lost at C stays lost at every larger C, which is what makes S7.R10's bisection return the largest C*. A unit test samples this on the implementation.
- **L7.6 Onset.** If S7.R11 gives H_start, every callback's first job released after the session is up completes within its R, and every later one too (L7.1), so by H_start every callback has a covered job and none after it is unbounded. If S7.R12 gives H(→ m), the same holds from the request for mode m: the executor reaches its next spin within the running callback's R plus L_sw, and the old mode's jobs are drained by then. Each term is one stated fact or one S7 verdict; with any absent the horizon is a gap, never zero (L7.3).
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

  a hazard with an FTTI,  each level it runs (rlm's rows),  on the realized level L4
 ───────────────────────────────────────────────────────  [S8.R5r]
  D_r + waited + release + R_κ + settle ≤ its deadline (FTTI, or the level's within),  else refuse on a safety image,
  report otherwise;
  D_r = L + R_take + W + ε + g + R_mon     (the realized detection, below; ε only on a row judging max_latency)
  R_κ = S7's response time of the one callback κ that carries the level's reaction path (M1's carries relation),
        measured from κ's nominal release, so κ's own release jitter is inside it and is not charged again;
  release = how long κ may wait to be released after the verdict: a timer's period T, else the period of the
            sched task that runs it (as S8.R5);
  waited, settle = as S8.R5 (each dwelling level run above, and the safe state's settle)
```

**The realized detection term.** (Amended 2026-12-17, nano-ros #6880: rlm v0.3.48 retired the subscriber's
`max_age`; the window below is its successor `max_outage`, and the rule that reads a stamp is the one judging
`max_latency`, `late-take-runtime`, whose late takes do not restart the window.) A monitor judged by the clock
rather than by an arrival (`silence-runtime` over a sub row's outage window, `min-rate-runtime` over its rate
window)
reports on the first check after its window closes, and the executor checks at the start of a spin, before it
dispatches. The window restarts at the last
sample the executor took, not at the fault: the last sample sent before the fault may still be in flight, and then
queued until a pass takes it. A pass credits what it took at its end (#6586). So the detection is:

- **L, the transport delay:** the last sample before the fault reaches the executor at most L after it was sent.
  That's a stated transport fact (RFC-0150 §6, the hop delay δ); unstated is a gap.
- **R_take, the take:** the pass that takes that sample ends at most R_take after the arrival. The credit is at the
  pass's end, after every callback it dispatches, so R_take is the largest S7 response time among the callbacks of
  the monitored executor's level.
- **W, the window:** the row's outage window (its `max_outage_ms`, or an armed contract `deadline` when shorter),
  or two rate windows for `min-rate-runtime`, since a stream that stops just after meeting its quota for one
  window is judged short only when the next one closes.
- **g, the park's wake granularity:** the window's close is one of the park's deadline sources (#6586), so the
  park ends at the close to within the finest wake the port can express. It defaults to the timing profile's tick
  on a tick-driven kernel. On a tickless kernel or a hosted port it is a gap until the port states it.
- **R_mon, the check's response time:** S7's response time of a job at the monitored executor's level with
  execution time C_check (the check, a timing-profile term), release jitter g, and the level's own blocking. The
  executor may be in the middle of one of its own callbacks when the window closes, and the check waits for it,
  which is the level's non-preemptive blocking, B(κ).
- **ε, the clock offset (a row whose `max_latency` is judged at run time only):** a lateness detector also
  judges each taken sample's latency as the image's epoch clock minus the sample's `header.stamp`, so it reads the stamp of a clock that may not
  be its own (#6308). If the stamping clock is behind the monitor's by up to ε, a sample is judged late up to ε
  after it is. ε is zero only when the stamp is provably the image's own epoch clock:
  - every node upstream of the topic is a node of the image's model, on its real-time clock (`use_sim_time` as
    resolved, parameter files included). ROS nodes conventionally forward their input's stamp, so a topic received
    from outside anywhere upstream may carry an outside stamp;
  - and no other image of the bringup may run alongside this one. The model is one image's launch, so a sibling
    running at the same time could publish any of its topics. Only images declared in one `[image_alternatives]`
    group never run together.

  Two images on the same board type are never one clock: an image names a board type, not an instance. Otherwise ε
  is the largest offset bound among the image's networks (`[network.<n>.clock] sync`, `offset_bound_us` in the
  board network file), and a gap while any of them states none. A network's bound is defined to bound the offset
  between any clock on it and any clock whose stamps can reach it, through a gateway or not. That makes the
  largest one sound for a stamp arriving over any of them. Without that definition, a stamp from beyond a gateway
  would differ by up to the sum of both networks' bounds, so whoever states the bound states it for the reach. A clock ahead of the monitor's makes it judge early instead: a
  false trip, which costs availability, not the FTTI, so ε is charged once, here.

`silence-runtime` and `min-rate-runtime` judge local take times and publication counts, never a stamp, so ε does
not apply to them. `max-latency-runtime` is no hazard's detector (`ftti_budget` picks none for it).

**When S8.R5r abstains.** A level is not judged realized, and on a safety image that is a finding (S8.R7's
voice: no realized FTTI is shown), when any term has no bound:
- κ's verdict is Misses, MeetsWeaklyHard (its misses are tolerated, which is no bound for a hazard) or
  Unanalysable;
- the reaction path is an event chain across nodes (S7.R6's chain latency is not written);
- no single callback carries the path;
- any callback at the monitored executor's level has a verdict without a bound (Misses, MeetsWeaklyHard or
  Unanalysable). R_take is a maximum over all of them, so one unbounded member leaves it unbounded. The finding
  names that callback, and the maximum is never taken over the bounded ones alone;
- L, g or C_check is unstated, or ε for a row whose `max_latency` is judged at run time.

S8.R5 still holds as the necessary check on the declared terms. S8.R5r is the sufficient one on the realized
terms. A realized total can be lower than the declared one (R_κ ≤ D_κ, and the declared max_latency is D_κ),
or higher (the declared check charges W alone for detection).

```
  the safety profile requires modes M for the requirement's integrity level,  the achieved modes do not include M
 ───────────────────────────────────────────────────────  [S8.R6]
  finding

  no mode
 ───────────────────────────────────────────────────────  [S8.R7]
  finding:  refuse on a safety image,  report otherwise                   (G6)
```

**Totality.** Every requirement is tried against S8.R1 to S8.R3 independently, and gets every mode it qualifies for, or S8.R7. S8.R4 adds requirements, and terminates because S8.R4 refuses cycles, so the set of monitors is well-founded. S8.R5, S8.R5r and S8.R6 add findings.

**Lemmas.**
- **L8.1 Coverage (G6).** Every requirement in the image has at least one mode, or a finding that refuses a safety image and is reported on any other.
- **L8.2 Mode soundness.** A requirement in mode Construction holds on the running image under A1 to A3 (L7.1, L7.4). One in mode Runtime holds up to the stated sacrifice. One in mode Monitored has each violation detected within its detection time, provided the monitor's own requirement is met (S8.R4).
- **L8.3 FTTI.** If S8.R5 passes, a fault is detected and its reaction completes within the hazard's FTTI, under the same assumptions as its terms.
- **L8.4 Realized FTTI.** If S8.R5r passes for a level, then for a fault at t₀ the level is entered by t₀ + its total, under A1 to A3. *Argument.*
  1. The last sample sent before the fault leaves by t₀ and arrives by t₀ + L. The pass that takes it ends by t₀ + L + R_take, and credits it there, so the window restarts by then and closes by t₀ + L + R_take + W. A sample sent before the fault can only restart the window earlier, and none is sent after it. On a row whose `max_latency` is judged at run time a sample that is late is also judged late by its stamp at most ε after it is, so its verdict is due by the same close plus ε.
  2. The close is a deadline source of the park, so the executor's task is ready by t₀ + L + R_take + W + g.
  3. The check is the first thing its spin does. Once ready, it waits for at most the callback of its own level already running, plus the higher levels' interference. That's a job at that level with cost C_check and jitter g, so by S7 (L7.1) the verdict is out by t₀ + D_r.
  4. The verdict requests the reaction. κ is released within `release` of it and completes within R_κ of its nominal release (L7.1; R_κ counts from the nominal release, jitter included).
  5. Every dwelling level above, and the settle, add as in S8.R5.

  Each step's bound is one S7 verdict or one stated fact. Where any of them is absent, S8.R5r abstains rather than assuming, which is G6's rule.

**Evidence.** L8.1 by construction plus a property test that no requirement is left without a mode or a finding (W4). L8.2 from L7.1 and the mechanisms' tests. On QEMU (W8): inject an overrun, a burst and a missed deadline, and observe the enforcement and the detection within the stated times.

**Code.** S8.R5r is the `ftti-realized` pass on RIR (RFC-0151 D8, #6311). It needs `rta`, reads the hazards' declared budgets that `ftti_budget` writes onto TIR, and reports each realized term with its source, so `nros rt why` prints the same breakdown. Its detection term rests on the window being a park deadline (`Executor::monitor_window_next_due_us`, #6586). The pieces exist and are not joined: `contract_monitors` (the monitor rows), `ftti_budget` (S8.R5, already a build error), `callback_record::check_model` (the refusal of unanalysable inputs on a safety image), and the budget gates and `deadline_policy` in the executor. W9 adds the plan itself as one artifact per image, written by `nros configure` beside the sizing descriptor, and the coverage check.

## 4. The composition theorem

**Assumptions.**
- **A1.** Every execution time C used bounds the real one (measured, from a tool, or stated; a missing C is never assumed).
- **A2.** Every external input honours its release keys (`min_interarrival`, `max_rate`, a reservation), and every transport delay δ used bounds the real one.
- **A3.** Every construct S6 relies on is Native or Backfill, and behaves as its row in G5 says.
- **P-group and P-lock** (section 3.2): every mutually exclusive group lies in one level on one core, and the executor lock is held for one callback at a time.
- **P-wake** (section 3.2): every wake of a level is a member release or a named periodic source with a stated period, and a component's tick runs only after its own callbacks. Stated by the executor (`nros_node::executor::wake_sources::WAKE_SOURCES`, #6832) and charged as `rta::PassWake`: a drain wake as a session drain job, a turn wake as one pass of its level, an unrated turn as a `wake-rate` gap.
- **P-inventory** (section 3.1): every endpoint the image creates is an instance of its declared inventory, within its count. It is not assumed: S1.R16 and S1.R17 enforce it at run time, so it holds on every image the build accepted (L1.5).

**Theorem.** If S1 to S8 satisfy their lemmas, and A1 to A3, P-group, P-lock and P-inventory hold, then on the running image:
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
- Chain bounds are proved, not only cited (RFC-0154 D8, 2026-12-14): the composition theorem and its segment lemmas are proved in Lean, and each build's chain bounds are checked against them by a certificate rlm emits. Per-callback response times enter that proof as hypotheses until a mechanised response-time analysis checks them too.

## 6. Transport: what the system guarantees end to end, over any RMW and link

> **Ruled (2026-12-10, user):** three views, with guarantees resting only on the realization (6.2); a conformance status per QoS policy and link class, checked at build time (6.4); and every RMW parameter below QoS treated as system configuration, read from the build now (6.6). Shared media, relays and loss (6.5) were ruled the same day, with lossy best-effort over a link that states n > 0. The component model (6.3) and the evidence levels (6.7) were accepted for now, to be revisited when the first shipped profiles and the conformance kit have been used against them.
>
> History (2026-12-10): the user ruled 6.5, with lossy best-effort over a link that states n > 0; then accepted 6.3 and 6.7 for now.

### 6.1 The problem

ROS nodes are written to be portable: the same node runs over zenoh-pico, XRCE-DDS, Cyclone DDS, uORB or a user's own RMW, and over TCP, UDP, serial, CAN, IVC, RPMsg or a user's own link. A node states its needs as ROS QoS. But ROS QoS is a coarse feature set that an RMW is expected to implement: it says "reliable", not how many retransmission rounds, at what timeout, over which medium. And an RMW may implement a policy fully, partly, or not at all, and the answer can depend on the link: reliable delivery over TCP is a different thing from reliable delivery over a lossy serial line, and may not exist on a datagram-only CAN link.

nano-ros's aim is that the system guarantees things end to end. So the guarantee cannot come from the QoS a node asked for. It has to come from what the chosen RMW actually does on the chosen link and board.

### 6.2 Three views

| View | Written by | What it says | Portable |
|---|---|---|---|
| **Node** | the node author, in code | ROS QoS: reliability, history and depth, durability, deadline, lifespan, liveliness | yes: the same node on any RMW and link |
| **System** | the integrator, in the contract | end-to-end requirements: a chain's `max_latency` and `miss`, a subscriber's `max_latency`, `max_outage` and `availability`, a topic's `lossless` (`max_age` and `drop` until rlm v0.3.48) | yes: they state outcomes, not mechanisms |
| **Realization** | derived, from the RMW profile, the link profile and the board's facts | for every hop, the components that actually run: queues, the tasks that drain them, retransmission, fragmentation, relays, the medium | no, by design: it is per deployment |

Neither the node author nor the integrator writes the realization. The derivation builds it, and **every guarantee rests only on the realization**. QoS shapes the realization (a depth becomes a queue size, "reliable" selects a retransmission stage) but is not itself a guarantee.

The same node, asking for `RELIABLE, KEEP_LAST(5)`, is realized differently on three deployments:

| Deployment | Realization (illustrative) |
|---|---|
| zenoh-pico over TCP | queue(5), the publishing call, TCP retransmission (bounded only with a link loss fact), the router as a relay, the read task, queue(5) |
| XRCE-DDS over serial | queue(5), stream history, heartbeat rounds, the serial FIFO, the agent as a relay |
| zenoh-pico over CAN | fragmentation into k frames, arbitration on the shared bus, and reliability as its profile states it, possibly unsupported |

The application code and the contract are the same in all three. The verdicts differ, and that is correct.

### 6.3 Components: one interface for every RMW and link (accepted for now)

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
- A sample published and taken in the same image has its own list, `local`. It holds no link, fragment, retransmit or relay. A backend that states none leaves a gap: local delivery is never assumed free (#6688).
- Component kinds are those of 6.3: `queue`, `server` (a task, or polled by the executor), `link`, `retransmit`, `fragment`, `relay`, and the black box.
- A parameter is a reference, never a value: a build knob by its name in the knob registry, a board fact by `board = "<key>"`. A literal value is a parse error (6.6).
- A Conditional status carries its condition as a boolean expression over facts, with conjunction and simple arithmetic, for example `ceil(max_message / fragment.mtu) <= queue.depth`.
- A `link` on a shared medium says `medium = "shared"` and names the bus facts table it is analysed with (6.5).

**Two checks, deliberately separate.** QoS conformance protects the node author's expectation that the policy they asked for holds. The end-to-end check (S3, S7, S8) protects the system's requirements, and depends only on the realization, not on whether QoS was honoured literally: a `lossless` requirement can hold over a link the integrator states is loss-free even with best-effort QoS, and fail over a lossy link even with reliable QoS.

### 6.5 Shared media, relays and loss (ruled)

- **A shared medium is one resource.** A CAN bus or an Ethernet segment carries many hops, some from other images, and their frames interfere. The link component takes its kind's arbitration analysis (for CAN, response-time analysis over every frame identifier, Davis, Burns, Bril and Lukkien 2007; for switched Ethernet, network calculus) over every flow the system declares on that medium, plus background traffic the integrator states as an arrival curve. With no statement of background traffic, the medium is unbounded. So transport analysis runs at system scope, across images, which the system build already resolves.
- **Relays are unbounded unless stated.** The zenoh router and the XRCE agent are outside the analysis; a hop through one is bounded only when the deployment states the relay's turnaround, and that turnaround must hold under the relay's stated load, since a relay serves every client.
- **Loss is (m, K) everywhere**, so lost messages and deadline misses compose by one rule (weakly-hard constraints, Bernat, Burns and Llamosí 2001; a lost packet is a miss in networked control). A reliable stage gives zero loss only when the link states its most consecutive losses and that is within the retransmission rounds; its delay then grows by up to that many timeouts. Without that fact, "reliable" means eventually delivered, not delivered in time, and the profile says so. Best effort is lossless only over a link that states n = 0; over a link that states n > 0 it is lossy by up to n frames in a row, and one lost frame loses its message, so frame loss (n, K_f) is at best message loss (n, ⌊K_f/k⌋) for a message of k frames. The delivered rate of a topic is at least the publisher's rate times 1 − m/K, composed over the hops.

### 6.6 Below QoS: system configuration, read from the build (ruled)

What lies below QoS (heartbeat period, retransmission rounds, batching, history sizes, socket timeouts, a backend task's placement in the transport band) is RMW configuration that belongs to the system, not to the node. The derivation reads it from the image's resolved build configuration, never from a copy in the profile: the profile names the knob, and the value comes from the build. For example, zenoh-pico's socket timeout sets the drain period of its single-threaded mode, so a restated value could only drift. A later step may let the derivation choose these values to meet the end-to-end requirements (synthesis); for now they are facts.

### 6.7 Evidence and conformance tests (accepted for now)

Every claim in a profile carries its evidence: **declared** (the author states it), **tested** (a conformance test passes on QEMU) or **measured** (checked on the target board). One generic harness drives any component through its interface: it measures the largest delay under load, the loss under injected link loss, and each task's cost. User transports earn evidence the same way shipped ones do. A safety image accepts only tested or measured claims; elsewhere a declared claim is used and every verdict resting on it is tagged (P3).

### 6.7a The rule for each component kind (W13)

Each white-box kind of 6.3 has one rule from a message of b bytes arriving as η (S3.R1) to a delay interval, a loss and, where it has one, a rate-latency service curve β(t) = R·max(0, t − L) for S3.R8. A message is cut into k = ⌈b / payload⌉ frames, payload being the message bytes a frame carries after the protocol's own header (`fragment.payload`). B is the link's byte rate: its bandwidth over the bits a byte costs on the wire (10 on an 8N1 UART). Code: `nros-orchestration-ir::transport_delay`, with hand-computed goldens.

| Kind | δmin | δmax | Curve (R, L) | Unbounded when |
|---|---|---|---|---|
| queue | 0 | 0: its wait is the next server's busy period, so its guarantee is its loss: η_in(δmax(server)) ≤ depth, else overwrite-oldest and refuse-write lose the excess and block pushes back on the publisher (a blocking term in its S7 R) | (∞, 0) | the next server's δmax is |
| server, task | Rmin | R from S7, which covers its own backlog through the busy period | (∞, R) | S7 gives no R |
| server, publisher (`local` only) | 0 | R from S7 of the publishing callback, which does the work inside its publish call and can be preempted before it is done | (∞, R) | S7 gives no R |
| server, executor-polled | Rmin(io) | P + R(io): a message landing just after a poll waits a spin period P, then the io pseudo-callback's response, measured from its periodic release. Assumes η_in(P + R(io)) ≤ n, the messages one poll drains | (∞, P + R(io)) | P or R(io) is unknown |
| fragment | 0 | 0: it sets k | (∞, 0) | – |
| link, point-to-point | least wire bytes / B (0 when the least framing is unstated) | the FIFO busy period over every flow the link carries: the session's other topics and its control frames, not this hop alone, each cut at the fragment stage's payload; assumes one FIFO transmit queue | sole flow only: R = B·b / (w·b + k·c), L = (w·p_max + c) / B, for worst wire bytes w·p + c a frame | bandwidth or worst overhead is unstated, or the flows need more than B |
| link, shared (CAN) | 0 | the level-i busy period of the hop's identifier i over every flow on the bus, from every image, plus the stated background and errors (6.5). The hop's own flow is derived from its message, each fragment cut into frames on its own. On a single-shot bus a retransmit stage's resends are load too, one whole message for each error within t plus its round time, which does not depend on the loss it causes. Loss is zero with retransmission; single-shot, best effort loses the messages in a row that n errors can destroy within (n − 1)·T + J + δmax | none: the hop keeps the per-stage sum | no background traffic or error model is stated, a controller on several identifiers has no priority queue, the bus is overloaded, or (refused) one identifier has two transmitters |
| retransmit | 0 | the lost rounds' time: n rounds of the round time (the timeout or heartbeat period, the control frames each way, the receiver's processing and the resend), or Σ_{i<n} RTO_i under backoff; the final, successful attempt is the link stage, listed after it once | (∞, δmax) | the link states no max_consecutive_loss n |
| relay | 0 | its stated turnaround under load | (∞, turnaround) | the turnaround is unstated |
| black box | stated δmin | stated δmax | (∞, δmax) | δmax is unstated |

Each stage counts its arrivals as the stages before it deliver them: the hop's jitter plus every earlier stage's δmax − δmin (S3.R3's rule, applied inside the hop), and unbounded after an unbounded stage. A publisher server is the exception: the hop's input is already released at J + R (S3.R1), so the stage widens no arrival. It does count in the hop's δmax, because L8.4 measures L from the publish call, and a sample sent just before a fault can land as late as the callback's completion. A hop served by a retransmit stage puts each message on the link up to 1 + r times, r = min(n, the round limit), so the link's load counts every copy; the other flows a link carries are stated with their own resends. The link's curve charges the framing per message, so a burst of several messages is never served faster than the wire carries it. A reliable endpoint on a hop with no retransmit stage is a finding, and its loss is the link's, as for best effort. δmin must be a lower bound, because S3.R3 turns δmax − δmin into jitter, so a link states its least framing (`overhead.min`) for it. The hop's δmax is the stages' sum (S3); S3.R8 composes their curves when every stage states one.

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

## 9. Design rationale

Each decision below states what was chosen, the alternatives, the argument that the choice is better (a proof, a counterexample against each alternative, or a dominance result from the literature), and the cost accepted. A decision whose argument is weaker than the others says so; those are the places a better design may still exist.

### 9.1 Rank paths, not callbacks or nodes

**Chosen.** rlm ranks paths; a callback takes the most urgent rank among the paths it carries (S4).

**Alternatives.** (a) Rank nodes, as the code does today. (b) Rank callbacks directly.

**Argument.**
1. *Requirements live on paths.* A `max_latency`, a `supervise:` and a chain's membership are all stated per path in the contract. Ranking anything coarser has to invent a rule for combining them first, and ranking callbacks directly has to rebuild the path-to-callback map the contract already implies. Starting from paths reads the facts where they are written.
2. *Chain-aware ranking needs the causal unit.* A chain is a sequence of paths; chain-aware priority assignment orders work by its position in a chain and the chain's slack (Choi et al. 2021; Teper et al. 2022). One callback can carry paths of two chains (7.1), so a callback does not have one position in one chain; only a path does.
3. *The projection is the least-interference sound choice.* Soundness requires u(κ) ≤ r(p) for every path p that κ carries: a callback must not run less urgently than any work it performs, or that path's analysis is wrong. Among all values satisfying that, u(κ) = min r(p) is the largest, that is the least urgent. So it is sound, and any other sound choice is more urgent, which only adds interference to everything below it. It is the unique optimum of "sound and least intrusive".
4. *Counterexample to (a).* A node with a 1 kHz control path and a 1 Hz logging path. Node ranking gives both callbacks the control rank, so the logging callback, which may run for tens of milliseconds, preempts every less urgent node and blocks the control callback whenever it is already running. Path ranking puts the logging callback at its own low rank. Node ranking is never better: by lemma L4.3, the node's most urgent callback keeps the node's rank, and every other callback can only become less urgent.
5. *Why not dispatch paths.* A path is not executable on its own: the executor runs a callback, which is the user's function, and a callback cannot be split without rewriting the user's code (7.1). So paths are ranked and callbacks are dispatched; the projection is the only bridge, and it is explicit.

**Cost accepted.** Two chains sharing a callback are coupled: the less urgent chain's callback runs at the more urgent chain's rank. The analysis stays sound (each chain uses the callback's real response time); only optimality is lost, and the coupling is reported.

### 9.2 Model callback groups

**Chosen.** S2 models each callback's group and type, derives exclusion from mutually exclusive groups, and requires (S2.R12) that a mutually exclusive group lies on one level and one core, or refuses.

**Alternatives.** (a) Ignore groups: treat callbacks as independent. (b) Treat a whole node as one group. (c) Enforce exclusion at dispatch with a lock per group.

**Argument.**
1. *A group is the only fact the author gives about shared state.* ROS defines a mutually exclusive group as "no two of these callbacks run at the same time", and node authors rely on it to protect data their callbacks share without locks. It is a correctness requirement of the user's code, not a performance hint. S2 states it in the same terms ("at most one callback of the group runs at any moment", section 3.2, ruled 2026-12-15), and the rule below is one way to keep it, not its definition.
2. *Against (a).* If the derivation ignores groups and places two callbacks of one exclusive group on different levels, they can run concurrently: preemption between levels on one core, or two cores. The user's unlocked shared data is then raced. That is a functional failure the timing analysis cannot see. And if the executor does enforce exclusion some other way, ignoring it makes the blocking term too small, so the response-time bound is unsound. Either way (a) is wrong.
3. *Against (b).* Treating a node as one group is sound but over-serialises: a node that declares a reentrant group, or two exclusive groups, for independent work loses the concurrency its author asked for, and every callback of the node blocks every other. It is strictly more pessimistic than modelling the declared groups.
4. *Against (c), for now.* A lock per group checked at dispatch lets members sit on different levels, but a lock shared across priority levels needs a resource protocol to bound blocking and avoid priority inversion: the stack resource policy (Baker 1991) or priority ceilings. The executor implements neither (W4 confirmed it never checks exclusion at dispatch, #6055). Keeping a group on one level gets exclusion with no new mechanism, because one worker runs a level and runs callbacks to completion. Its blocking term is exactly the preemption-threshold one, which is already analysed. So S2.R12 is the smallest construction that is correct today.

**Cost accepted.** All members of a group run at its most urgent member's rank, which promotes the less urgent members and adds interference to other work. (c) with a ceiling protocol removes that cost at the price of an executor mechanism; it is designed as Option A (9.16) and adopted when a worked example shows the promotion causing a miss.

### 9.3 Preemption levels: preemption threshold, not one task per callback or one task for all

**Chosen.** Callbacks are grouped into levels; levels preempt each other by priority, and inside a level callbacks run to completion on one worker (RFC-0108, S5).

**Alternatives.** (a) One task per callback, fully preemptive fixed priority. (b) One task for everything, non-preemptive (a single-threaded executor).

**Argument.**
1. *Dominance.* Preemption-threshold scheduling contains both alternatives as special cases: thresholds equal to priorities give (a), thresholds at the top give (b). So any callback set schedulable under (a) or (b) with some priority order is schedulable under preemption thresholds with the same order, and there are sets schedulable only under preemption thresholds (Wang and Saksena 1999).
2. *Memory.* (a) needs a stack per callback. Measured on in-tree FreeRTOS images, the worst stack peak of the application task was 36,152 bytes; one such stack per callback is beyond the RAM of the boards nano-ros targets, and kernels limit the number of priorities too (`configMAX_PRIORITIES`). Preemption thresholds were introduced to reduce the number of threads while keeping schedulability (Saksena and Wang 2000).
3. *Against (b).* Under (b) every callback can be blocked by the longest callback anywhere in the image, so one long callback makes every short deadline infeasible.
4. *Fewest levels.* S5 merges bands only where every member still meets its deadline, by a dynamic program over band boundaries, so it finds the fewest levels that keep the set schedulable for the given order.

**Cost accepted.** Within a level a callback can be blocked by one less urgent member's whole execution. That is the price of sharing a stack, and it is counted.

### 9.4 Fixed priority between levels, EDF only inside one

**Chosen.** Fixed priority between levels; EDF only as an option inside a level where the kernel or executor provides it.

**Alternative.** EDF across the whole image.

**Argument.** EDF has a better utilisation bound on one processor, but nano-ros must ground every assumption in a kernel construct (G5). Every supported kernel provides fixed task priorities; only Zephyr provides deadline ordering, and only among equal priorities. Global EDF would have to be built in the executor, which then gives up kernel preemption between callbacks. Fixed priority also has a mature, sustainable response-time analysis with blocking (9.5), and degrades predictably under overload: the least urgent work misses first, which is what a safety argument wants.

**Cost accepted.** Some callback sets that EDF could schedule are refused. **This argument is weaker than the others**: it rests on what kernels provide today. If a target offers native EDF, analysing an EDF level (S7.R3) becomes worthwhile, and it is listed as work. The closest prior analysis is Bell et al. 2025 (arXiv 2512.16926), on ROS 2's events executor; it assumes a Linux executor with an ordered event queue, so it is a starting point to adapt, not a bound to reuse.

### 9.5 Response-time analysis over the whole busy period

**Chosen.** Exact response-time analysis for fixed priority with preemption thresholds, examining every job of the level-i busy period (S7.R1).

**Alternatives.** (a) Utilisation tests. (b) Response-time analysis of the first job only. (c) Measurement on the target.

**Argument.** (a) Utilisation tests are sufficient only, and for deadlines shorter than periods and for blocking they are very pessimistic or do not apply. (b) For non-preemptive work, the first job is not always the worst: Davis, Burns, Bril and Lukkien (2007) showed the first-job analysis of CAN was optimistic for exactly this reason, so (b) is unsound. (c) Measurement observes behaviour; it never bounds it, and it cannot cover phasings it did not see. It is evidence (W8), not the verdict.

**Cost accepted.** Analysis time grows with the busy period; S7 caps it and reports a callback it could not bound.

### 9.6 Arrival curves propagated along topics

**Chosen.** A subscriber's arrivals are derived from its publishers (S3), and S3 and S7 are solved together as one fixed point.

**Alternatives.** (a) Require a rate key on every input. (b) Treat every input without a key as unanalysable.

**Argument.** The rate of a topic published by a timer path is already a fact of the system. (a) makes the author restate it, which breaks P2 (facts come from the system, never restated) and drifts the first time a timer changes. (b) needlessly refuses analysable systems on safety images. Arrival curves compose by addition at a topic and shift by jitter across a hop (real-time calculus), so derivation is mechanical. The fixed point is monotone in the jitters, so it converges or passes a bound and refuses (Tindell and Clark 1994).

**Cost accepted.** Holistic analysis ignores the offsets between related releases, so it is pessimistic. Offset-based analysis or compositional performance analysis with event-model correlation is tighter, and can replace it without changing the interface.

### 9.7 Chain composition belongs to ros-launch-manifest

**Chosen.** nano-ros produces the per-step facts (R, δ, T, J); rlm composes reaction time and data age (S7.R6).

**Alternative.** nano-ros composes chains itself.

**Argument.** A chain may cross a Linux host (play_launch) and an RTOS image (nano-ros). With one composition rule in rlm, both runtimes supply facts and the chain bound is computed once, by one definition. Two composition implementations would be two definitions of the same contract key, which is the inconsistency the contract semantics work exists to remove.

### 9.8 Total steps: build, degrade or refuse

**Chosen.** Every step is a total function, and every input reaches a rule that builds, degrades with a report, or refuses naming the missing fact.

**Alternative.** Best effort, with defaults for missing facts.

**Argument.** The theorem (section 4) holds only if every premise of every analysis is true. A default for a missing number makes a premise false while the verdict still reads as proven. Totality makes the set of premises explicit, and refusing exactly when a premise is missing preserves soundness without losing completeness on inputs that state their facts. This repository's own history shows the failure mode of defaults: an absent number counted as zero has produced optimistic results more than once.

### 9.9 Three assurance modes, not static proof alone

**Chosen.** Each requirement is assured by construction, at run time, or by monitoring (S8).

**Alternative.** Accept only requirements proven statically.

**Argument.** Static proof needs A1, a true bound on execution time, and on microcontrollers that is usually measured rather than proven. Run-time enforcement (a budget gate, a deadline policy) makes a bound hold even when C was underestimated, at a stated sacrifice. Monitoring detects what neither can prevent, and functional safety standards require detection and reaction within a fault-tolerant time interval regardless of how a bound was argued. Static proof alone would either refuse most real images or accept bounds resting on unverified C.

### 9.10 Guarantees rest on the realization, not on QoS

**Chosen.** Section 6: nodes state QoS, the integrator states requirements, and every guarantee rests on the derived realization.

**Alternative.** Derive guarantees from the requested QoS.

**Argument, by two counterexamples.** RELIABLE over TCP on a lossy link promises eventual delivery but no delivery time: a QoS-based guarantee would be unsound. BEST_EFFORT over a loss-free shared-memory link loses nothing: a QoS-based check would refuse a system that meets its `lossless` requirement. So guarantees from QoS are neither sound nor complete, while the realization decides both cases correctly.

### 9.11 A transport is a composition of components

**Chosen.** Every element on a hop has one assume–guarantee interface; shipped and user transports are white or black boxes of the same kind (6.3).

**Alternatives.** (a) One delay formula per backend. (b) Backend code evaluated at build time.

**Argument.** (a) is a separate unchecked argument per backend, and cannot describe a user's transport that the authors never saw. (b) makes the derivation's soundness depend on arbitrary code. Components with event-model interfaces are the established way to analyse heterogeneous systems compositionally (Henia et al. 2005; Thiele et al. 2000): each kind has one proven transfer rule, composition is checked at every interface, and a black box enters with only what it states. It is the only one of the three that is both checkable and open to transports nobody here wrote.

### 9.12 Loss as (m, K)

**Chosen.** Every loss model is a weakly-hard constraint: at most m losses in any K messages.

**Alternative.** A loss rate.

**Argument.** A rate says nothing about consecutive losses, which is what a control loop is sensitive to: 1 % loss as one burst of ten is not 1 % loss spread out. (m, K) bounds bursts, and composes with deadline misses by one rule, since a lost message and a missed deadline are the same event to the consumer (Bernat, Burns and Llamosí 2001).

### 9.13 Partitioned cores

**Chosen.** Each callback is placed on one core; each core is analysed as a uniprocessor.

**Alternative.** Global scheduling across cores.

**Argument.** Global fixed-priority analysis is far more pessimistic and less mature, and nano-ros runs one executor per core (RFC-0108 D5) on kernels whose multicore support is per-task affinity. Partitioning matches the construct and reduces analysis to the uniprocessor case, which is exact when the cores share nothing.

**What it leaves out (#6307).** Cores share caches, buses, the memory controller and DMA, and each slows the others down. No term of R(κ) bounds that, and a C measured with the other cores idle is optimistic. So on an image with more than one core every verdict carries the gap `core-interference`, which says the interference is not bounded; it never counts as zero. EASA AMC 20-193 and FAA AC 20-193 require each interference channel to be identified, then bounded or mitigated. An image whose core count nobody states is still analysed as one core, without this gap; that is open under #6307.

**Cost accepted.** Partitioning can waste capacity, and placing callbacks well is bin packing, which no fast rule solves optimally. S2.R13 (9.15) derives placement with an analysis-gated heuristic; a unit it cannot place is reported as not found, not as infeasible.

### 9.14 Where the argument is weakest

1. **The order comes from a heuristic.** rlm's chain-aware ranking is not an optimal priority assignment, and S5 merges levels but never reorders them. Closed by S5.R12 (9.15).
2. **Promotion by group (9.2)** costs interference that a ceiling protocol could avoid. Designed as Option A (9.16).
3. **Holistic jitter (9.6)** and **summing hop delays** (6.8) are pessimistic. Hop delays are closed by S3.R8 (9.15); chain jitter is deferred (9.17), and Option B removes it for chains that adopt logical execution time.
4. **EDF levels have no verdict (9.4)**: still open.
5. **Placement was authored, not derived (9.13).** Closed by S2.R13 (9.15).
6. **Everything rests on measured execution times (A1).** Run-time budgets and monitoring cover an underestimate today; Option C (9.16) makes the "by construction" verdict itself survive one.

Each of these is a loss of optimality, never of soundness: the design refuses or over-estimates, and never under-estimates.

### 9.15 Adopted refinements (ruled 2026-12-10)

Three of the weaknesses in 9.14 have a better design that costs little, and the user adopted them. Each is a rule of its step. S5.R12 is also written in section 3.5, in its place among the S5 rules.

#### S5.R12 — Search for a feasible level order when the chain-aware order fails

```
  S7 reports a miss with the chain-aware level order
 ───────────────────────────────────────────────────────  [S5.R12]
  order the levels by Audsley's assignment, lowest priority first:
    at each position, among the unplaced levels whose members all meet their deadlines
    with every other unplaced level above them, place the one the chain-aware order ranks least urgent;
  if some position has no candidate, the set is unschedulable for these levels: S7's misses stand
```

**Why it is optimal.** Audsley's assignment finds a feasible priority order whenever one exists, provided the schedulability test of a unit depends only on the *sets* of units above and below it, not on their order (Audsley 2001; Davis and Burns 2011). Here the unit is a level. A level's response times depend on the interference from the set of more urgent levels (a sum, which does not depend on their order) and on blocking that comes from its own members and, through the executor lock, from the set of less urgent levels (a maximum, which does not depend on their order either). So the test is compatible, and the search is optimal for the given level membership.

**Why it keeps the chain order where it can.** Audsley's assignment stays optimal whichever feasible candidate it picks at each position. Picking the one the chain-aware order ranks least urgent therefore costs no feasibility, and reproduces the chain-aware order exactly when that order is feasible.

**Interaction with merging.** S5 merges bands assuming an order. When S5.R12 reorders, S5 runs once more on the new order: merging can only reduce the number of levels, and the reordered set was already feasible, so the result stays feasible.

**Cost.** Build-time search over at most `max_levels` positions, run only when the default order misses. A reordering can lengthen a chain; S7 re-checks every chain, and the report names each level that moved and the chains it lengthened.

#### S3.R8 — Compose a hop's stages before bounding its delay

```
  every stage of hop h states a rate-latency service curve (rate R_i, latency T_i),
  and the input to h has a token-bucket arrival curve (burst σ, rate ρ ≤ min_i R_i)
 ───────────────────────────────────────────────────────  [S3.R8]
  δmax(h) = min( Σ_i T_i + σ / min_i R_i ,  Σ_i δmax(stage i) )   (curves concatenated: pay the burst once)
  otherwise:  δmax(h) = Σ_i δmax(stage i)                 (the per-stage sum of S3)
```

**Why it is tighter, and still sound.** Bounding each stage separately charges the input burst at every stage, and each stage's output burst grows by its own delay, so the sum counts the burst once per stage. Concatenating the stages' service curves first gives one service curve for the whole hop, rate min R_i and latency Σ T_i, which is itself a valid service curve for the hop, and the burst is charged once (Le Boudec and Thiran 2001, "pay bursts only once"). It is never worse than the per-stage sum of the same CURVES, each charged the burst. It can be worse than S3's per-stage sum, though, because a stage's δmax comes from its own rule, not its curve: a link's is its exact busy period, which for a sole flow with little upstream jitter is tighter than its curve with the burst charged (#6154 measured 36,251 µs composed against 15,417 µs summed on a serial hop into a router). Both are sound, so the hop takes the less. The composition wins where an earlier stage's jitter bunches arrivals at a rate-limited one: a 150 ms tx server ahead of an XRCE serial link gives 232,987 µs composed against 388,542 µs summed, because the sum charges the link for four bunched samples and the composition charges the burst once. The input's burst is the hop's own, σ = b·(1 + ⌈J/T⌉), ρ = b/T (Code: `transport_delay::{TokenBucket, concatenate, delay_bound}`).

**Arrival curve.** A sporadic or periodic publisher of messages of at most b bytes, period T and jitter J has the token bucket σ = b·(1 + ⌈J/T⌉), ρ = b/T. A stage that states no service curve keeps the hop on the per-stage sum, so nothing is assumed.

**Cost.** A component kind states its service curve, where it has one (6.3). That is a profile field, not a mechanism.

#### S2.R13 — Derive placement on multicore targets

```
  a callback, or a whole mutually exclusive group, has no authored core,  the target has n_cores > 1
 ───────────────────────────────────────────────────────  [S2.R13]
  place the authored units first; then the rest, most urgent first and, at equal urgency, largest C/T first:
    try the cores from least to most utilised;  accept the first core on which S7 still passes
    for every unit already placed there;
  if no core accepts a unit:  finding "no placement found", naming it
```

**Why this rule.** Partitioned placement is bin packing, which is NP-hard, so no fast rule is optimal. Ordering by urgency places the units whose deadlines are tightest while every core still has slack, and choosing the least-utilised core first leaves each core room for later units. Accepting a core only when the response-time analysis still passes makes every accepted placement schedulable by construction, not just within a utilisation bound. Analysis-gated decreasing-order heuristics are the established approach for partitioned fixed priority (surveyed by Davis and Burns 2011). Keeping an exclusive group whole is required by S2.R12.

**What a failure means.** The finding says no placement was *found*. It does not say none exists, because the heuristic is not complete. The report gives the unit and each core's reason, so an integrator can pin a unit by hand.

**Cost.** One incremental S7 run per unit and core tried. `SchedCaps.n_cores` comes from the board descriptor and the image's kernel configuration (S2's input).

### 9.16 Designed options, adopted when their trigger fires

These three are designed now, so the step that needs them can be taken without rework. Each is adopted only when its trigger is met.

#### Option A — A ceiling protocol for exclusive groups

**Trigger.** A worked example (W5) or a target trace (W8) where S2.R12's promotion makes a callback miss, and the ceiling protocol would meet it.

**Design.** Each mutually exclusive group is a resource whose ceiling is the level of its most urgent member. Each member runs at its own level. Each core keeps a system ceiling: the highest ceiling of any group with a member running. A job may start only if its level is above the system ceiling (the stack resource policy, Baker 1991). S2.R12 becomes: a group is one resource with its ceiling, and members may sit on different levels of one core. A group is still never split across cores.

**What it changes in the analysis.** A long, less urgent member's cost to mid-level work changes from interference, charged on every release in the busy period, to blocking, charged at most once. The blocking term becomes B(κ) = max C over members of groups whose ceiling is at or above κ's level, from less urgent levels. Mid-level work is still blocked while the member runs, because its critical section is the whole callback, so the gain is real only when the member is long and frequent relative to mid-level deadlines.

**Cost.** System-ceiling tracking per core in the executor, with a proof that it composes with the level workers.

#### Option B — Logical execution time for chains that need determinism

**Trigger.** A chain with a data-age requirement, or a stated need for deterministic timing, on a safety image. The contract needs a key to say it, which is a proposal to rlm.

**Design.** Each path on such a chain runs under logical-execution-time semantics: it reads its inputs at its release and publishes at its release plus a fixed interval Λ, at least its response-time bound R. The executor already provides these semantics.

**What it changes in the analysis.** Each step's output is released at fixed instants, so its output jitter is zero. S3's fixed point then has nothing to iterate on that chain, and its data age is exact: the sum of the intervals plus the sampling delays. It is also immune to response-time variation, since an early finish changes nothing observable. This is the standard answer for cause-effect chains in automotive software.

**Cost.** Higher average latency, since every step takes its full interval Λ. Missing Λ becomes a deadline miss, which S8 must assure like any other.

#### Option C — Mixed criticality, for execution times that may be underestimated

**Trigger.** A safety case that needs the "by construction" verdict to survive an execution time above its measured bound, beyond what a run-time budget and monitoring already give.

**Design.** A high-integrity callback states two execution times: C_LO, the measured one, and C_HI, a conservative one. The system starts in LO mode. If any high-integrity job runs past C_LO, the executor switches to HI mode and stops releasing low-integrity callbacks. S7 uses adaptive mixed-criticality response-time analysis (Baruah, Burns and Davis 2011), and S8 records the switch as a run-time enforcement with a stated sacrifice: the low-integrity work.

**Cost.** A mode switch in the executor, a second execution-time figure per high-integrity callback, and a new analysis.

### 9.17 Deferred

**Offset-aware analysis** for chain jitter (tighter than the holistic fixed point of 9.6). It needs correlated event models across the chain, and is large. It is deferred until a worked example shows the holistic bound refusing a chain that offsets would admit. Option B removes most of the need for chains that adopt it.

### 9.18 The endpoint inventory: a declared, finite envelope, joined at build time

**Chosen.** The contract declares a finite inventory per node instance, including endpoints created after the first spin (`deferred`), how many instances (`count`), and run-time choices from a finite set (`OneOf`). The build joins the probe's rows against it in both directions, and the executor refuses any registration outside it (S1, ruled 2026-12-10).

**Alternatives.** (a) Trust the probe's rows as the inventory. (b) Check only at run time, sealing the set at the first spin. (c) Read endpoints from the source. (d) Drive the probe through every branch with scripted inputs. (e) Require generated, typed endpoint handles instead of the ROS API.

**Argument.**
1. *Against (a).* The probe runs the code up to the first spin. A publisher created in a callback, and an image subscription chosen after `camera_info` arrives, are never seen, so the analysis would miss their callbacks and the theorem's coverage lemma would fail silently.
2. *Against (b).* It is sound but late: a mismatch shows up on the target, after flashing, for every endpoint the build could have checked. The build-time join answers before the image exists for everything the probe reaches, and the run-time check is left only what the probe cannot reach.
3. *Against (c).* The standard API takes run-time strings and values, often built in helper functions, loops or from parameters, and launch remaps rename them afterwards. Reading source finds call sites, not endpoints.
4. *Against (d).* Every node would need a scenario per branch, nobody can show the scenarios are complete, and the declaration is shorter than the scenarios.
5. *Against (e).* It gives a compile-time answer, but only by leaving the standard ROS API, which every node written for ROS 2 uses. It remains possible as an opt-in on top of this.
6. *Why the envelope is enough.* The analysis needs a finite, known set of callbacks with bounded releases and costs. A finite inventory, with deferred endpoints analysed from the start and a OneOf analysed at its worst member, gives exactly that, and the run-time check makes it an invariant rather than a hope. An endpoint that cannot be declared finitely (a name read from data, a count read from a parameter) cannot be analysed either, so refusing it loses no image the analysis could have accepted.

**Cost accepted.** An author must declare what the probe cannot see. A OneOf is analysed at its worst member, which over-reserves when the cheap member is chosen. A registration outside the inventory fails at run time with an error the node must handle, which is the enforcement's stated sacrifice.
