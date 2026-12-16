---
rfc: 0155
title: "Schedulable items: everything an image runs is one item with an owner, a cost and a release model, scheduled from those properties and its causal chains"
status: Draft
area: build-toolchain-codegen
since: 2026-12
last-reviewed: 2026-12-16
tracked-by: ["#6848"]
amends: [0150, 0151]
supersedes: []
superseded-by: null
---

# RFC-0155 — Schedulable items

**Status:** Draft. Proposed 2026-12-16 at the user's direction (#6848); the user reviews it before any code.
Authors: nros 142 (draft). Co-authors, by area: nros 118 (analysis), nros 133 (chains, RFC-0154), nros 139
(runtime). Their review is pending; each section names what it needs from them.

## Summary

Everything an image runs becomes a **primitive schedulable item**. Each item has:
- an **owner**: a component, the transport, a monitor, or a runtime service;
- a **cost**: a measured execution-time boundary;
- a **release model**: periodic, sporadic, or triggered by another item.

Items are linked by the **events** they produce and consume, so the image is one causal graph. Items are
mapped onto **worker threads** (RTOS threads, each with fixed scheduling properties) **from those properties, the
chains through them and the system's resources**, not from where the code happens to run today. A tool derives
the mapping and the user can pin any part of it (D8). The analysis counts every item the same way. One generated item table feeds both the
runtime and the analysis IR, so the two cannot disagree. An item with no stated release model is a gap, never a
default.

## Motivation

The verified map on #6820 (comment 7754349534, read from main `7de4427c17`) shows two kinds of work.

**Component callbacks** are scheduled and analysed as tasks, with a measured cost and a release.

**Everything else runs inside the boot level's pass under the executor lock**, and is mostly counted nowhere:
- the transport, wherever it has no thread of its own;
- every contract monitor check;
- parameter and lifecycle services;
- the executor-wide chores;
- component ticks;
- the judgement and reaction hooks after each callback;
- idle wakes.

Where the analysis does count such work, it puts it somewhere other than where it runs:
- the zenoh read task sits above every level even on boards where it runs inside the boot pass;
- monitor checks are placed at the level of a node that reads the guard topic.

The in-flight rulings on #6820 and #6832 fix this one piece at a time: the tail lock, ticks and wake sources.
The user's direction (#6848) is to stop fixing it piecemeal and give every kind of work one model.

## Design

### D1 — The item taxonomy

An item is the smallest unit the scheduler dispatches and the analysis counts. It runs under one hold of
whatever lock it needs, and only that hold.

| Kind | Owner | Example items | Today (#6820 map) |
| --- | --- | --- | --- |
| `callback` | a component | timer, subscription, service, client response, action callbacks | a task of its level |
| `tick` | a component | the component's `tick`, triggered by its own callbacks (#6820) | counted nowhere |
| `judge` | the callback it follows | deadline and route judgement after a callback | counted nowhere |
| `reaction` | a monitor | a hazard or route reaction hook (#6714) | counted nowhere |
| `monitor` | a monitor | one contract monitor's check (rate, latency, age, hazard, route deadline) | an uncharged overhead at the wrong level |
| `service` | the runtime, for a node | one parameter request, one lifecycle request | counted nowhere |
| `transport` | the transport | read on data, lease, keepalive, a poll where the stack cannot wake us | a backend task above every level, or nothing |
| `chore` | the runtime | overrun and jitter accounting, stack and liveness checks, rosout and `/diagnostics` flush, clock and parameter reconcile | counted nowhere |
| `guard` | whoever triggers it | a guard condition's callback | dispatched like a callback, with no kind of its own |

The owner decides **attribution**: an item is charged to its owner, never to a component or a level it is not
specific to. The level is a placement decision (D4), not an owner.

*Needs 139:* the list of chores is the runtime's, and each must be split or merged into items deliberately. An
item that is too fine costs a hold and a slot. One that is too coarse holds the lock for work that does not need
it.

### D2 — The release model

Every item states exactly one release model:

```
release  := periodic  { period, phase?, jitter? }
          | sporadic  { min_interarrival, burst? }
          | triggered { by: <item>, on: <event>, delay? }
          | absent                                   -- a named gap; never a default
```

- **periodic**: a timer, a transport lease or keepalive, a monitor check, a chore that runs on its own period.
  The period is a stated value: a contract key, a knob, or a runtime default. It is emitted into the item
  table, so a default is stated too (D6).
- **sporadic**: an external input with a known minimum distance: a subscription fed from outside the image,
  or a service request with `min_interarrival` (#6712).
- **triggered**: released by an event another item produces. Examples: a subscription by its transport
  read, a tick by its component's callbacks, a judgement by its callback, a reaction by a violation. The
  release inherits the producer's, with jitter bounded by the producer's response time. This is RFC-0154's
  event source.
- **absent**: the item exists and nobody stated how often it runs. It is a gap named after the item, and a
  safety image denies it (RFC-0151 Q8).

A wake is the release of an item. RFC-0150's P-wake becomes a property of the item table: nothing wakes a
level except an item's release.

### D3 — Edges

An edge is an event one item produces and another consumes:

```
edge := <item> --<event>--> <item>      event ∈ { data(topic), request(service), reply(service),
                                                   violation(monitor), completion(item), signal(guard) }
```

For example:
- `transport.read --data(/scan)--> callback(/planner/on_scan) --data(/cmd)--> transport.write`;
- `monitor(/route_a) --violation--> reaction(/route_a)`;
- `callback(x) --completion--> judge(x)` and `callback(x) --completion--> tick(component(x))`.

Chains (RFC-0154) are paths in this graph. The graph also lets the build refuse what #6833 refuses at run time:
an item that waits on another item placed on its own level, with no other thread to run it.

*Needs 133:* the edge vocabulary must be RFC-0154's, with no second one. Event sources there (periodic,
sporadic, event, aperiodic, fault-triggered, request) map onto D2 one to one. The `completion` edge is new.

### D4 — Placement

Items are placed onto worker threads (D8) by rules over their properties. "Level" below means a worker thread: today each
level is exactly one worker thread, and D8 replaces that fixed mapping.

1. **The boot level is not a catch-all.** It holds only the items placed there, like any other level. Today's
   owned pass, which runs everything in one hold, goes (Q1).
2. **The lock is held per item.** An item takes the executor lock for itself and releases it before the next
   item. The port must hand the lock to the most urgent waiter (#6820's addendum; a per-port fact with a test).
   Without that handoff a level's run is charged as one hold.
3. **A triggered item is placed at or above its producer's urgency when it lies on a chain with a deadline.**
   Otherwise it goes on its owner's level. So a transport read that feeds an urgent subscription is placed to
   serve it, and is not left at the bottom.
4. **System items get a level by rule, and a project can override it.**
   - Transport reads go at the urgency of their most urgent consumer chain, or on their own task where the
     RMW has one.
   - Lease and keepalive go just above the level whose session they keep alive.
   - Safety monitors and their reactions go at the most urgent level among the routes they supervise.
   - Services and chores go to the least urgent level.
5. **Placement reports what it chose and why** (one line per system item), like the core placement does today.

*Needs 118:* rule 3 interacts with the fixed point (inherited releases). The rule must converge.

### D5 — What the analysis counts

Every item is a task in the analysis, with its own cost, release and blocking. Today's special terms become
ordinary items:
- the pass-tail sum (#6820 R1);
- the tick term (#6820);
- `pass_chores_us`;
- `idle_poll_us`;
- `monitor_check` (outside realized FTTI);
- the backend task.

The kernel overheads (RFC-0150 S7) stay as they are: they are not items. A chain's bound (RFC-0154) is computed
over items, edges included, so a transport read or a reaction hook on a chain is charged where it runs.

*Needs 118:* which of #6820's terms survive as a convenience and which disappear.

### D6 — One source of truth

The build derives one **item table** from the SystemModel, the `nros.toml` overlay, the knob registry and the
probe. For each item it records:
- id and kind;
- owner;
- cost boundary;
- release model;
- edges;
- placement;
- lock need.

The runtime is built from that table: its slots, its timers and its wake routing. The analysis IR reads the same
table. Neither re-derives a period, a level or an edge. A default is written into the table as the value the
runtime will use.

### D7 — Static cost

An item costs RAM only if the image has it. The table is derived per image and sized by the same machinery as
the pools (the sizing descriptor, RFC-0100). A kind the image does not use generates no slot.

**Measured (139, 2026-12-16).** One executor slot costs **273 bytes** of static RAM for `thumbv7m-none-eabi`
(mps2-an385, `alloc` + `rmw-cffi`, main `7de4427c17`). This was computed from the executor's storage layout,
not read off a running image.
- About 170 bytes is one callback-group scheduling entry, which holds three name strings of 64, 64 and 32
  characters. Every slot reserves one, whether or not it has a group.
- About 100 bytes is the dispatch entry, the slot tag, the context binding and the per-callback timing
  counters.

Neither figure includes the item's own state or any thread stack. For comparison, a scheduling context costs
112 bytes and a node 1,224 bytes.

Two consequences:
- **A slot without a group entry costs about 100 bytes**, so a system item (which has no callback group) costs
  about that. One item per chore is then affordable: about 0.5 KB per executor for 5 chores. The count of 5 is
  139's, and D1 fixes the real list.
- **A cheaper group table** (an index into names stored once) saves about 170 bytes on every existing
  callback slot. It is its own migration step, whatever Q3 decides.

Items keep the timing counters: an item's cost is measured, which is the point of D5.

### D8 — The item → worker-thread mapping

The user's second direction on #6848: a **worker thread** is an RTOS thread with scheduling properties fixed at its
creation:
- a priority;
- a core affinity;
- a stack size;
- whatever else the RTOS fixes then, such as a preemption threshold or a time slice.

Today's "one level = one worker thread" is one possible mapping, not the model. The mapping from items to worker threads is
derived.

**Review of today's mapping** (#6820's map):
- One worker thread per level. The boot level's worker thread carries every system item, so the load is uneven by
  construction.
- Items of one chain are often on different worker threads: a transport read on the boot level, the subscription on
  another, a reaction hook back on the boot level. So every hop pays a hand-off: a wake, a context switch, and a
  preemption where the next worker thread is more urgent. Each hop also adds the producer's response time to the
  consumer's jitter.

**What the mapping weighs:**

1. **Causal chains.**
   - *Co-locating* a chain's items on one worker thread, in causal order, lets them run back to back. There is no
     hand-off and no preemption between them, and an inherited release has no extra jitter.
   - The price is that a worker thread runs its items to completion: every item on it can be blocked by the longest
     other item on it (RFC-0150 L2.3), and they all share one priority.
   - *Splitting* a chain costs, per cross-thread edge, one job's overhead (o_rel + o_sched + o_cs, RFC-0150
     S7) and a preemption where the consumer is more urgent. In return, an urgent item is not stuck behind a
     long one.
   - The mapping co-locates where the blocking that adds still meets every deadline, and splits where it does
     not.
2. **Load balance.**
   - Per core: the utilization of the worker threads placed there stays within what the analysis can bound.
   - Per worker thread: no worker thread becomes a catch-all. A worker thread whose blocking term dominates its own items'
     response is split.
3. **System resources.**
   - Cores.
   - Stack per worker thread: measured peaks, as each image prints at boot today (issue 1146).
   - The RTOS's thread and priority limits, e.g. `configMAX_PRIORITIES` and Zephyr's tier pool.
   - The cost of each extra worker thread: its stack, a scheduling context of 112 bytes (D7), and more context
     switches.

   A mapping that needs more than the board states is refused, naming the resource.

**Who chooses: both.**
- A tool derives the mapping from item properties, chains and the board's resources, as RFC-0079 already
  allocates priorities. The derivation is a heuristic, and its results are never trusted on their own:
  1. it starts from the chains with deadlines;
  2. it merges each chain's items onto one worker thread while the blocking fits;
  3. it splits where it does not;
  4. it balances cores, largest utilization first;
  5. it allocates priorities per RFC-0079;
  6. it then merges worker threads until the resource limits hold.
- The user may pin any item to a named worker thread, and any worker thread's properties. As RFC-0079 and
  `placement_is_unauthored` already rule, an authored fact wins for that fact only, and the report names
  every derived choice it displaced.
- The build prints the mapping it used: each worker thread with its properties and items, and why (co-located for
  chain X, split for deadline Y, merged for resource Z).

**How the analysis checks a mapping**, derived or authored alike:
- Each worker thread is a fixed-priority, non-preemptive (run-to-completion) server of its items on its core.
- An item's bound is its own cost, plus blocking by the longest other item on its worker thread (and by lock holders,
  S7.R1-lock), plus interference from more urgent worker threads on its core.
- A chain's bound charges the hand-off overhead and jitter on each cross-thread edge, and nothing on a
  co-located edge.
- The resource checks (stack sum, thread count, priority range) run on the same table.
- A mapping that misses a deadline or exceeds a resource is reported with the item, the chain and the term
  that broke it. On a safety image it is denied.

### D9 — Bounds at three levels, from the one item table

The user's third direction on #6848. Once every item and its attributes are stated, the build analyses bounds at
three levels. All three come from the item table (D6) under the chosen mapping (D8), and the report shows all
three, each with the assumptions it rests on.

1. **Per item.** Every item gets a worst-case response-time bound, system items included: a transport read, a
   monitor check, a chore. Otherwise it gets the name of the missing attribute (cost, release model, placement,
   lock protocol). The bound is RFC-0150 S7's response-time analysis over the item's worker thread:
   - its own cost;
   - blocking by the longest other item on its worker thread, and by lock holders;
   - interference from more urgent worker threads on its core;
   - the kernel overheads.
2. **Per chain.** Every cause-effect chain gets an end-to-end bound over the item graph (RFC-0154), on both
   end-to-end latency and data age. The path's system items are counted where they lie: a transport read
   ahead of a subscription, a judgement or reaction after a callback. Each cross-thread edge is charged its
   hand-off overhead and jitter; a co-located edge is charged nothing. Otherwise the chain gets the missing
   fact, the path and the bound it would close (RFC-0154's report).
3. **Whole system.** All worker threads are checked to be schedulable *together*: every item bound and every
   chain bound must hold at the same time under the one mapping, not each under its own assumptions. Alongside
   that, the resource checks:
   - per-core utilization within the analysis's bound;
   - the stack sum against the board's memory;
   - the thread count and priority range within the RTOS's limits;
   - lock blocking under each lock's stated protocol.

   The whole-system verdict is the conjunction: Bounded only if every item and every chain on the image is
   Bounded and every resource check holds.

**One fixed point, not three analyses.** Inherited releases (a triggered item's jitter is its producer's
response time) make the levels depend on each other. So the item bounds are computed once, in the
inherited-release fixed point that RFC-0150 S3/S7 already defines, extended from callbacks to all items.
The chain bounds read the converged item bounds, and the system verdict reads both. A level never re-derives
what another computed.

**Assumptions are part of the result.** Each bound lists the premises it rests on, with the evidence class of
each cost (measured or declared), so a reader can see what a bound would lose if a premise failed:
- P-group, P-lock and P-wake;
- the lock handoff per port;
- the stated release models.

A safety image denies any level whose verdict is not Bounded, under RFC-0151 Q8 and its one recorded exception.

*Review:* 118 (the item and system levels, the fixed point) and 133 (the chain level, RFC-0154) review this
decision on the draft pull request. Their findings are recorded here before the user's review.

## Migration order

1. Land the in-flight steps: #6820 (the end-of-pass lock, event-driven ticks, named wake sources), #6832, #6714,
   #6833 and #6819.
2. **A cheaper callback-group table** (D7): names stored once and indexed, which saves about 170 bytes per
   slot. It is independent of everything else here.
3. **The item table, read-only**: generate it, check it against the runtime's actual dispatch, and report the
   gaps. Nothing changes at run time.
4. **The analysis counts items** (D5), replacing the special terms.
5. **The runtime dispatches system items as items**, one kind at a time:
   1. services;
   2. judgement and reactions;
   3. monitors;
   4. chores;
   5. transport.

   Each step moves work out of the owned pass and is gated by a test that the item's hold is its own.
6. **Placement by rule** (D4), with overrides.
7. **The derived item → worker-thread mapping** (D8), checked by the analysis; one worker thread per level stays the
   starting point until the derivation is trusted.
8. Remove the owned pass's catch-all, per Q1.

## Questions for the user

- **Q1. The owned pass.** (a) Remove it: every image runs items through levels. (b) Keep it as a single-level
  mode for C users of `spin_some`, but dispatch items one hold each inside it. Recommendation: (b), since it
  keeps the rclc-style API working.
- **Q2. Transport reads.** By default, on their own task where the RMW supports one, or placed on a level by D4
  rule 3? Recommendation: by rule 3. An own task stays an explicit choice.
- **Q3. Chores.** One item per chore, or one per level? Recommendation: **one per chore**, because without a
  group entry a slot costs about 100 bytes (D7, measured). Each chore is then measured and placed on its own.
- **Q4. Missing release models on a safety image.** Recommendation: denied, as RFC-0151 Q8 rules for every
  unstated fact.
- **Q5. Who chooses the item → worker-thread mapping?** (a) The user only. (b) A tool only. (c) The tool derives it
  and the user may pin any part. Recommendation: (c), with the derived mapping printed and every displaced
  choice reported.
- **Q6. May one worker thread carry items of different criticality** (a safety monitor beside a logging chore)?
  Recommendation: not on a safety image, where safety items get worker threads of their own. Elsewhere yes.

## Changelog

- 2026-12-16: D9, bounds at three levels (item, chain, whole system) from the one item table, from the user's
  third direction on #6848.
- 2026-12-16: D8, the item → worker-thread mapping, added from the user's second direction on #6848. Q5 and Q6 added.
- 2026-12-16: drafted from the user's direction on #6848 and the verified map on #6820.
