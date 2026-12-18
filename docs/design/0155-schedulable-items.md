---
rfc: 0155
title: "Schedulable items: everything an image runs is one item with an owner, a cost and a release model, scheduled from those properties and its causal chains"
status: Accepted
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
mapped onto **execution contexts the RTOS provides** (D17) **from those properties, the chains through them
and the system's resources**, not from where the code happens to run today. The contract, launch files and user
code stay RTOS-agnostic: the mapper derives the method for each target, and the build refuses where no method
on that target can make a guarantee (D17). The analysis counts every item the same way. One generated item table feeds both the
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

### D0 — Primitive concepts, and the closed world

The user's direction of 2026-12-16 (on #6848): the design is founded on primitive concepts, and **every
runnable job on the target, drivers and transport included, is part of the whole-system scheduling and resource
analysis**. Every later decision is stated in these terms:

| Concept | Definition |
| --- | --- |
| **job** | one execution of an item, from its release to its completion |
| **item** | a piece of code that runs as jobs, with an owner, a cost, a release model and a placement (D1, D2) |
| **event** | what one item's job produces and another consumes: data, a request, a reply, a violation, a completion, a signal, an interrupt (D3) |
| **release model** | when an item's jobs can be released: periodic, sporadic, triggered by an event, or absent (D2) |
| **execution context** | where a job runs: a **worker thread** (an RTOS thread with fixed priority, affinity and stack) or an **interrupt context** (a vector with a fixed hardware priority) |
| **resource** | what jobs share or consume: a core, a lock, stack and heap memory, a link's bandwidth |
| **mapping** | the assignment of items to execution contexts, and of contexts to cores (D8) |

**The closed world.** The item table (D6) lists every item that can run on each core of the image, whoever wrote
it:
- nano-ros's own items: callbacks, ticks, judgement, reactions, monitors, services, chores;
- the transport's items: zenoh-pico's read and lease tasks, XRCE's pump, Cyclone DDS's receive and
  housekeeping threads;
- **driver and network-stack items**: an Ethernet or CAN driver's receive path, lwIP's `tcpip_thread`, NetX
  Duo's IP thread, smoltcp's poll;
- **interrupt handlers**: each interrupt source in the board's timing profile, the kernel tick included;
- any other thread the application or the board starts.

Each is an item with an owner, a cost and a release model, even when nano-ros neither wrote nor dispatches it. A
foreign thread is an item whose execution context is its own worker thread, with the priority the RTOS gives it.
Work that preempts without being a job, namely the kernel's scheduling decision, context switch and
cache-reload cost, stays a per-job overhead (RFC-0150 S7), not an item.

**Premise P-closed: no runnable work exists outside the table.** It is checked, never assumed:
- the build composes the table from every owner's declaration (D6);
- at boot, the runtime compares the threads and interrupt vectors the RTOS reports with the table, and
  refuses to start a safety image on a mismatch;
- a test pins the comparison on every shipped board.

A thread or vector with no entry is reported as **unlisted work**, a gap that sinks every bound on its core.

### D1 — The item taxonomy

An item is the smallest unit the scheduler dispatches and the analysis counts. It runs under one hold of
whatever lock it needs, and only that hold.

| Kind | Owner | Example items | Today (#6820 map) |
| --- | --- | --- | --- |
| `callback` | a component | timer, subscription, service, client response, action callbacks | a task of its level |
| `tick` | a component | the component's `tick`, triggered by its own callbacks (#6820) | counted nowhere |
| `judge` (a named term, not an item) | the callback it follows | deadline and route judgement after a callback, including `check_deadline_miss`'s hook call (#6820 R6). It stays **inside its callback's hold**, as a named term like the tick, so no other level runs between a callback and its verdict and the stamps it reads cannot move (139's review) | counted nowhere |
| `reaction` | a monitor | a hazard or route reaction hook (#6714) | counted nowhere |
| `monitor` | a monitor, or the runtime's own supervision | one contract monitor's check (rate, latency, age, hazard, route deadline); the runtime's timer-overrun, release-jitter, stack-headroom, alive-supervision and silence-credit checks, each with its own period | an uncharged overhead at the wrong level, or nowhere |
| `service` | the runtime, for a node | one parameter request, one lifecycle request | counted nowhere |
| `transport` | the transport | **one `drive` item per session**, with several releases (data arrival, the session's next timer for lease, keepalive and query timeout, a poll where the stack cannot wake us). zenoh-pico runs these as one queue in one call, so they cannot be placed or measured apart. Where the RMW runs its own thread, the item is that thread's and is pinned (D10 case 7) | a backend task above every level, or nothing |
| `chore` | the runtime | the violation reports (triggered by a violation) and the `/rosout` pump (triggered by a log record); both are triggered, not periodic | counted nowhere |
| `guard` | whoever triggers it | a guard condition's callback | dispatched like a callback, with no kind of its own |
| `driver` | a driver or network stack | an Ethernet or CAN receive path, lwIP's `tcpip_thread`, NetX Duo's IP thread, smoltcp's poll, Cyclone DDS's receive threads | partly: a few as backend tasks, most nowhere |
| `interrupt` | the board | each interrupt source in the board's timing profile, the kernel tick handler | RFC-0150 S7 charges stated sources above every level; unstated ones are a gap |
| `foreign` | the application or the board | any other thread started on the target | nowhere |

**Not items:**
- **Dispatch overhead, C_turn.** Every turn of a worker does bookkeeping that belongs to dispatching itself:
  the readiness scan over its slots, crediting its timers, the liveness check-in, freeing released entries. It
  has no owner and no release of its own, and cannot move to another thread. It stays a per-turn overhead,
  charged with every release on that worker (D5).
- **Set-up reconciles** (`/rosout`, parameter services, simulated time): they run until settled and then cost
  one comparison a turn, which is inside C_turn. Their settling phase belongs to the start-up mode (D10 case 10).

The owner decides **attribution**: an item is charged to its owner, never to a component or a level it is not
specific to. The level is a placement decision (D4), not an owner.

The list above is the runtime's, from 139's review of what a pass does today (#6855).

### D2 — The release model

Every item states exactly one release model:

```
release  := periodic  { period, phase?, jitter? }
          | sporadic  { min_interarrival, max_gap?, burst? }    -- each fact may be absent or refused
          | triggered { by: [<item>, ...], on: <event>, merge?, count?, delay? }
          | once                                     -- start-up only (D10 case 10)
          | absent                                   -- a named gap; never a default
merge    := any | sync { exact | approximate <W> | timeout_any <τ> }   -- RFC-0154 D3's table
```

- **periodic**: a timer, a transport lease or keepalive, a monitor check, a chore that runs on its own period.
  The period is a stated value: a contract key, a knob, or a runtime default. It is emitted into the item
  table, so a default is stated too (D6).
  An unstated `jitter` is 0 **only because** the kernel tick is charged on every timer release, as
  (T, J + tick) (RFC-0154 D5, #6786). An unstated tick is a gap, never 0.
- **sporadic**: an external input with a known minimum distance: a subscription fed from outside the image,
  or a service request with `min_interarrival` (#6712). It carries **two** facts, as RFC-0154 D4 needs:
  `min_interarrival` bounds interference, and `max_gap` (the longest gap, i.e. the minimum rate) bounds data
  age. Each is separately absent or refused: a request from outside the image has its longest gap refused,
  not absent (#6712). An **aperiodic** source is `sporadic` with both facts absent, so the report names both.
- **once**: a one-shot item, such as a boot-time action. It is taken out of the steady state (RFC-0150
  S7.R11) and analysed in the start-up mode (D10 case 10), so it does not count as `absent` against a safety
  image.
- **triggered**: released by an event another item produces. Examples: a subscription by its transport
  read, a tick by its component's callbacks, a judgement by its callback, a reaction by a violation. The
  release inherits the producer's, with release jitter **J + R⁺ − R⁻ of the producer** (RFC-0154 D2's
  output event model). It is released at the producer's completion, so the producer's own jitter carries
  through (#6820's tick ruling). The value is J + R⁺ while no best-case bound R⁻ is stated.
  `merge` is the contract's: `any` (each producer's release triggers, so arrivals sum, D10 case 2) or a `sync`
  policy, which releases once per matched set (`exact`: at most the slowest input's rate; `approximate`: with
  RFC-0154's M4 wait; `timeout_any`: bounded by the inputs and τ). `count` bounds how many
  consumer releases one producer release can make with no gap between them: one monitor check fires a
  reaction per hazard or route, charged worst case as all firing (#6714). It is stated, or derived from the
  monitor rows. This is RFC-0154's event source.
- A **transport drain** (#6832) is an item of kind `transport`, released by link frames, with its rate from
  the deployment's `[net]` rate and MTU. The items it makes ready are `triggered { by: <drain> }`.
- **absent**: the item exists and nobody stated how often it runs. It is a gap named after the item, and a
  safety image denies it (RFC-0151 Q8).

A wake is the release of an item. RFC-0150's P-wake becomes a property of the item table: every wake is an
item's release, a drain included, and nothing else wakes a worker thread.

### D3 — Edges

The item graph has **two relations over the same events** (133's review), because RFC-0154 bounds a hop by how
the consumer reads:
- **release edges** decide when an item runs. D2's `triggered`, D10 cases 1–3 (cycles, fan-in, bursts) and
  the arrival curves are about these;
- **data-flow edges** decide what a chain carries. RFC-0154's chains are paths over these.

```
edge  := <item> --<event>--> <item> : <read>
event ∈ { data(topic), request(service), reply(service), violation(monitor), completion(item), signal(guard) }
read  ∈ { triggering, sampled { latest | queue } }      -- the code's InputKind::{Triggering, Sampled{buffer}}
```

- A **triggering** read is both a release edge and a data-flow edge: the consumer is released by the message.
  Its hop is event-triggered (δ⁺ + R⁺ of the reader), and its arrivals are the producer's.
- A **sampled** read (`buffer: latest` or `queue`) is a data-flow edge only. The reader runs on its own release
  model and its hop waits for the reader's next release. Treating it as triggered would drop that wait and
  under-state data age.
  - **Which path reads it** is a fact the contract states: `paths.<p>.reads: [<sub>]` (rlm v0.3.50). A sampled
    subscription that no path `reads:` is read by its node's timer paths.
  - **The wait** is one function, rlm's `consequence::read_wait_ms`. A timer reader waits one period plus
    jitter (RFC-0154's M2). An input-triggered reader waits for its trigger's worst gap: the triggering
    subscription's `max_outage`, otherwise the triggering topic's period plus the producer's jitter. With
    neither, the hop is Absent, naming `max_outage`.
  - **`queue` changes the reader's cost and the loss, not the hop.** A sampled read drains the queue on each
    release. The hop's wait and the oldest item's data age are the same as for `latest`. The reader's job
    handles up to `min(depth, ⌈wait / producer's minimum inter-arrival⌉)` messages, and that count goes into
    the reader's cost. Arrivals beyond `depth` in one wait are lost. A `queue` read by two paths is refused
    (`reads-queue-shared`), because the first reader drains it.
  - **"The producer adds no load" holds only where the runtime buffers without a callback**, as nano-ros's
    executor buffer does. In rclcpp, a sampled subscription is a callback that stores the message, and other
    paths read what it stored. That storing callback is a triggering edge and costs one job per arrival. A
    subscription that is both sampled and triggering is a warning in rlm (`sampled-triggering`), not an error.

For example:
- `transport.drive --data(/scan): triggering--> callback(/planner/on_scan) --data(/cmd)--> transport.write`;
- `monitor(/route_a) --violation--> reaction(/route_a)`;
- `callback(x) --completion--> tick(component(x))`.

`judge` has no edge: it is a named term inside its callback's hold (D1), so judgement adds to the callback's
cost, not to a hop.

**The `completion → tick` hop.** A chain can carry data through component state: a callback writes it, and the
tick publishes. RFC-0154 has no such hop, so this RFC states its lemma: an event-triggered hop with δ = 0,
released at J + R⁺ of the callback, and back to back under P-order when co-located (D8).

The other events map onto RFC-0154 one to one:
- `request` and `reply` are its request source, released at the client's rate.
- An action is three services plus two topics, so no action-specific edge is needed.
- `signal(guard)` is today's guard hops (`j + r`).
- `violation` starts a fault-triggered chain (D9).

The graph also lets the build refuse what #6833 refuses at run time: an item that waits on another item placed
on its own level, or two worker threads that wait on each other.

### D4 — Placement

Items are placed onto worker threads (D8) by rules over their properties. "Level" below means a worker thread: today each
level is exactly one worker thread, and D8 replaces that fixed mapping.

1. **The boot level is not a catch-all.** It holds only the items placed there, like any other level. Today's
   owned pass, which runs everything in one hold, goes (Q1).
2. **The lock is held per item.** An item takes the executor lock for itself and releases it before the next
   item. The port must hand the lock to the most urgent waiter (#6820's addendum; a per-port fact with a test).
   Without that handoff a level's run is charged as one hold.
3. **A triggered item is placed at or above its producer's urgency when it lies on a *triggering* chain with a
   deadline.** A sampled reader gains nothing from that: its latency comes from its own timer.
   Otherwise it goes on its owner's level. So a transport read that feeds an urgent subscription is placed to
   serve it, and is not left at the bottom.
4. **System items get a level by rule, and a project can override it.**
   - A session's `drive` item goes at the urgency of its most urgent consumer chain, unless the RMW runs its
     own thread. **One drive takes whatever the link holds, for every subscriber of the session**, so placing
     it for an urgent consumer raises the whole link's traffic to that urgency: its interference is the whole
     link's rate (D10 case 5). Placement reports that, naming the bulk streams carried up. Today only the boot
     level's worker can drive a session; letting another worker drive one is a runtime change (migration
     step 5), not a placement setting.
   - Safety monitors and their reactions go at the most urgent level among the routes they supervise.
   - Services and chores go to the least urgent level.
5. **Placement reports what it chose and why** (one line per system item), like the core placement does today.

**Convergence** (118's review). Rule 3 reads only static properties (chain membership, deadlines, the
producer's urgency), never response times, so the placement is fixed before the fixed point runs. The fixed
point then converges by monotonicity: J grows with R and R with J, iterating from J = 0 is non-decreasing, and
it stops when nothing moves or at a round cap, where a still-moving item is Unbounded and never guessed.

### D5 — What the analysis counts

Every item is a task in the analysis, with its own cost, release and blocking. How it blocks and interferes
depends on its realization (D17): preemptively as an R1 or R3 thread, non-preemptively inside an R2 or R4
thread; D17's limited-preemption analysis covers both on one core. Today's special terms become
ordinary items:
- the pass-tail sum (#6820 R1);
- the tick term (#6820);
- `pass_chores_us`;
- `idle_poll_us`;
- `monitor_check` (outside realized FTTI);
- the backend task.

Interrupt handlers and the kernel tick are `interrupt` items: periodic or sporadic, in an interrupt context
above every worker thread, counted with their own cost and release, as RFC-0150 S7 already charges stated
interrupt sources. Only the kernel's per-job overheads (the scheduling decision, the context switch, the cache
reload) stay per-job terms and are not items. A chain's bound (RFC-0154) is computed
over items, edges included, so a transport read or a reaction hook on a chain is charged where it runs.

**What happens to each of #6820's terms** (118's review):

| Today's term | Under items |
| --- | --- |
| pass-tail sum (`whole_tail`) | survives only as the **no-handoff fallback**: without D4 rule 2's lock handoff, a worker thread's run is charged as one hold |
| per-piece max | becomes D8's blocking by the longest other item on the worker thread |
| tick term | a `tick` item, `triggered{on: completion}`, at J + R |
| `pass_chores_us` | split three ways: **C_turn**, the dispatch overhead charged per release on the worker; the runtime's supervision checks, as periodic `monitor` items; and the two triggered `chore` items |
| `idle_poll_us` | a per-wake chore item; it shrinks to nothing once services are items released by their own requests |
| `monitor_check` | a periodic `monitor` item |
| reaction hook | a `reaction` item, `triggered{by: monitor, count}`; post-callback hook calls are part of `judge` |
| backend task | one `transport` drive item per session |
| the caller-mode drain edge (#6852) | the drain is a `transport` item placed by D4 rule 4, and its consumers are `triggered{by: drain}` at J + R of the drain |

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

**Every premise in the table is generated from, or tested against, the build's own predicate.** #6852 showed
why: a descriptor said the zenoh transport ran on its own thread on ThreadX, where the build actually drives it
from a worker thread, so the analysis rested on a premise the build contradicted.

**The table is not required for every image** (139's review). Three kinds of image have no table, or not all
of it:
- a C or C++ program that uses the API by hand, with no bringup;
- an entity created at run time;
- anything the host probe recorded about the transport, which describes the host's transport, not the
  target's (#6832).

The rule:
- **no table: no bounds and no refusal.** The report says the image is unanalysed;
- **with a table:** a registration that matches no row is refused, or reported, by the same rule as the
  declared inventory (RFC-0150 S1.R16).

**The matching key is fixed now**, because joining probed and declared rows on the wrong name has caused
several bugs. An item's key is `(owner, kind, name)`:
- **owner:** the node's fully qualified name, or `runtime`, `transport:<session>`, `board`;
- **kind:** D1's kind;
- **name:** the contract path for a callback, the endpoint's resolved name for an endpoint-driven item, and
  the source's registry name for a system item.

One function computes it, and the build, the runtime and the analysis all call it. Nothing joins on a
callback's label.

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

Items keep the timing counters: an item's cost is measured, which is the point of D5. A per-wake chore item
costs one slot per worker thread, not one per wake. Only **two** chore items exist (D1), not 5 as first
counted.

**An R1 or R3 item costs a thread, not only a slot** (D17): its stack and the RTOS's control block, both board
facts. The mapper weighs that against the board's stated RAM (D17, compress step).

**Slots are also a capacity.** A ready set is a bit mask, so an executor has at most 256 slots, and system
items use some of them. They are counted in the same derivation as callbacks, so an image near the limit is
told at build time, not when it runs.

### D8 — The item → worker-thread mapping

The user's second direction on #6848: a **worker thread** is an RTOS thread with scheduling properties fixed at its
creation:
- a priority;
- a core affinity;
- a stack size;
- whatever else the RTOS fixes then, such as a preemption threshold or a time slice.

Not every execution context is an RTOS thread. On RTIC a level is an interrupt-priority task that runs to
completion on one shared stack, and bare metal has a single context. The same model applies with the
properties those contexts lack (a stack of its own, an affinity) left absent.

**Callback groups weigh on the mapping.** Two items of one mutually exclusive callback group, placed on
different worker threads, still exclude each other: each is a blocking term for the other. That term is a reason
to co-locate them, and the derivation weighs it.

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
- A pin is never in the contract, a launch file or user code, which stay RTOS-agnostic (D17). It may sit
  only in the **per-target deployment configuration** (today's `[tiers.<n>.<rtos>]` tables and the board
  record), where an integrator constrains one target. As RFC-0079 and `placement_is_unauthored` already rule,
  such a pin wins for that fact only, and the report names every derived choice it displaced. A pin under
  which a guarantee cannot hold is refused like any other unmappable guarantee, never honoured with a weaker
  bound.
- The build prints the mapping it used: each worker thread with its properties and items, and why (co-located for
  chain X, split for deadline Y, merged for resource Z).

**How the analysis checks a mapping**, derived or authored alike:
- (D17 replaces the fixed-attribute assumption: an item may also be its own thread, or a thread with a
  preemption threshold, and a shared thread's priority may follow its item. What follows is the R2/R4 case.)
- Each worker thread is a fixed-priority, non-preemptive (run-to-completion) server of its items on its core,
  with a **stated dispatch order** among its ready items: by rank (RFC-0150 S2's within-level rank) or FIFO.
  Among items released at the same instant, **data-flow precedence comes first** (D10 case 12): a producer
  runs before its consumer, and rank or registration only breaks ties between unrelated items. The order is a
  premise (P-order and P-precedence), stated by the runtime and pinned by a test.
- An item's bound is:
  - its own cost;
  - **interference within its worker thread**: under rank order, every higher-or-equal-rank item on the same
    worker thread (RFC-0150 L2.3's same-level term); under FIFO, every other item that can be queued ahead of
    it;
  - blocking by the longest lower-rank item on its worker thread, and by lock holders (S7.R1-lock);
  - interference from more urgent worker threads on its core;
  - the kernel overheads per job (RFC-0150 S7), which are not items.
- **The hand-off overhead is charged once** (133's review): o_rel + o_sched + o_cs goes into the R⁺ of the item
  released by a cross-thread wake, never again on the edge, and a co-located consumer needs no context switch,
  so its R carries no o_cs. The edge itself contributes only the inherited jitter. A co-located edge thus pays
  no hand-off overhead, but its consumer is still released at J + R of its producer and
  still waits behind whatever the worker thread dispatches in between. "Back to back" holds only under the
  premise **P-order**: a co-located triggered item is dispatched before any item released after its producer.
  The runtime states it and a test pins it. Without it, the consumer is charged like any other item on its
  worker thread.
- **The derivation's outer loop** (merge and split) terminates because each step only merges or splits over a
  finite item set. The verdict always comes from a full fixed point on the final mapping. A trial during the
  derivation may analyse only a first round to rank candidates, but never to accept one.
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
2. **Per chain.** Every cause-effect chain gets an end-to-end bound over the item graph's data-flow edges (D3,
   RFC-0154), on both end-to-end latency and data age. Otherwise the chain gets the missing fact, the path and
   the bound it would close (RFC-0154's report). The path's system items are counted where they lie, with
   these rules from 133's review:
   - **each hop's lemma follows its read**: a triggering hop is event-triggered, and a sampled hop waits for its
     reading path's next release (D3: M2 for a timer reader, the trigger's worst gap for an input-triggered
     one). The hand-off overhead is already in each item's R⁺ (D8), so it is not added
     again;
   - **a transport hop inside the image is items, not a cut.** Its segment is R⁺(write item) + δ⁺ +
     R⁺(receive interrupt, where stated) + R⁺(drive). The drive's interference already includes the whole
     link (D10 case 5). RFC-0154 D5's cut (one maximum inter-arrival plus one WCRT of the crossing) is used
     only where one side has no items: a hop that leaves the image, or a clock-domain change, which adds ε;
   - **a polled drive makes the receiving hop sampled**: when the drive is released by its poll timer rather
     than by the frame, the hop is M2 at the poll period (RFC-0154 D2's receiver sampling). The lemma is
     chosen from the drive's release model on that board;
   - **caller-mode drives are an expected gap**: where a worker thread runs the drive (ThreadX, bare metal,
     stm32, XRCE, POSIX with `multi_thread=0`; #6852), the drive's R⁺ needs the board's
     `zenoh.drive_io_cost` (#6861). Until it is stated, every chain through a received message on those
     boards is Absent naming that key. This is correct, not a regression;
   - **a fault-triggered chain starts at the fault**: a chain whose first edge is `violation` adds the
     monitor's period, plus its R⁺, as its source term (RFC-0154 D4), so detection time is not lost;
   - **cycles**: a release cycle is refused or rate-limited at the item level (D10 case 1), never unrolled
     here. A **feedback loop** (a data-flow cycle holding at least one sampled edge) is stated as a chain
     whose input and output are the same single topic X. Its route splits X's publisher into a start copy
     (charged 0) and an end copy, so the chain traverses the loop exactly once and is composed like any
     other chain. Its latency is the immediate-forward reading: from a publication of X to the first later
     publication of X that depends on it or on any newer one, so an overwriting `latest` read does not make
     the bound unsatisfiable. A release cycle that crosses images stays refused (RFC-0154 D7). A data-flow
     loop that crosses images is bounded through RFC-0154 D7's cut, which needs each crossing publisher's
     stated maximum inter-arrival time; without it the verdict is Unanalysable, naming that key;
   - **batching**: a subscription last in one drain's dispatch order waits behind the frame's other
     consumers. D8's within-worker interference already charges that under rank order.
3. **Whole system.** All worker threads are checked to be schedulable *together*: every item bound and every
   chain bound must hold at the same time under the one mapping, not each under its own assumptions. Alongside
   that, the resource checks:
   - per-core utilization within the analysis's bound;
   - the stack sum against the board's memory;
   - the thread count and priority range within the RTOS's limits;
   - lock blocking under each lock's stated protocol;
   - heap and pool memory against the sizing descriptor (RFC-0100);
   - each link's bandwidth against the traffic every item puts on it (RFC-0150 §6).

   All of it covers every item in the closed world (D0), drivers, transport, interrupts and foreign threads
   included, not only nano-ros's own.

   The whole-system verdict is the conjunction: Bounded only if every item and every chain on the image is
   Bounded and every resource check holds.

**One fixed point, not three analyses.** Inherited releases (a triggered item's jitter is its producer's
response time) make the levels depend on each other. So the item bounds are computed once, in the
inherited-release fixed point that RFC-0150 S3/S7 already defines, extended from callbacks to all items.
The chain bounds read the converged item bounds, and the system verdict reads both. A level never re-derives
what another computed.

**A gap names what it sinks.** On a shared core, one `absent` item leaves every less urgent item on that core
unbounded, so a non-safety item's gap can sink a safety item's bound. The report names each gap with the bounds
it sinks ("bounds X, Y, Z"). Where isolation is stated (another core, a server budget), an item outside the
isolation does not affect bounds inside it.

**Assumptions are part of the result.** Each bound lists the premises it rests on, with the evidence class of
each cost (measured or declared), so a reader can see what a bound would lose if a premise failed:
- P-closed, P-group, P-lock, P-wake, P-order, P-precedence and P-nosuspend;
- the transport's drive mode (its own task or driven by a worker thread, #6852);
- the **no-loss premise** behind "reaction time equals data age" (Günzel et al., ECRTS 2023; RFC-0154 D5 step
  4): through a `queue` read it is S3.R7's no-overwrite verdict, through `latest` a property of the lemma.
  Where it does not hold, only the metric that still holds is reported;
- the lock handoff per port;
- the stated release models.

A safety image denies any level whose verdict is not Bounded, under RFC-0151 Q8 and its one recorded exception.

*Review:* 118 reviewed the item and system levels and the fixed point on #6855 (2026-12-16); its findings are
folded into D2, D4, D5, D6, D8 and this section. 133's review of the chain level is pending.

### D10 — Edge cases that break a naive version, and the rule each one adds

Each case below is a small image where a straightforward reading of D0–D9 gives a wrong bound or none. The rule
after it is part of the design.

1. **A causal cycle.**
   - *Toy:* a subscription on `/a` publishes on `/b`, and another subscription on `/b` republishes on `/a`. Or
     a reaction hook publishes a message whose late arrival is itself a monitored violation.
   - *Flaw:* every item on the cycle is `triggered` and none has an independent rate, so the release model is
     defined only in terms of itself, and the fixed point diverges or, worse, converges at zero load.
   - *Rule:* the build finds every cycle (a strongly connected component of D3's release relation). A cycle
     is analysable only if some edge on it is rate-limited by a stated periodic or sporadic bound. An
     iteration bound belongs to the chain level (D9), not here. Otherwise every item on it is **refused**
     ("a causal cycle with no stated rate"). No statement other than a rate on the cycle fixes it.

2. **Fan-in.**
   - *Toy:* one subscription is fed by two publishers. Or a per-wake chore is triggered by every item on its
     worker thread.
   - *Flaw:* `triggered { by: <item> }` names one producer, so the second stream is lost.
   - *Rule:* `by` is a set. The consumer's arrivals are the **sum** of its producers' arrival bounds, each
     with its own inherited jitter. An unstated producer makes the sum a gap.

3. **Bursts and multiplicity.**
   - *Toy:* one monitor check fires three reactions, each reaction publishes, and each message reaches two
     subscribers: six releases with no gap between them, from one periodic check.
   - *Flaw:* (period, jitter) cannot express a burst, and a `count` applied at one edge only under-counts the
     product along a path.
   - *Rule:* internally every release model is an **arrival curve** η(Δ), the most releases in any window Δ.
     Periodic, sporadic and triggered models are ways of stating one, and `count` multiplies along each edge:
     η_consumer(Δ) = Σ over producers of count × η_producer(Δ + J_producer + R_producer). An unstated `count`
     is a gap, never 1.

4. **Batching and fragmentation at the transport.**
   - *Toy:* zenoh-pico batches several small messages into one frame, so one drain readies several
     subscriptions, or the same subscription several times. A large message spans several frames, so several
     drains ready one callback.
   - *Flaw:* "one drain, one consumer release" under-counts batches, and over-counts fragments.
   - *Rule:* the drain→callback edge's `count` is the most messages one frame can carry, from the MTU and the
     smallest serialized message on that stream. The consumer's arrivals are the minimum of that bound and the
     sender's own stated rate, if any, since both are sound upper bounds.

5. **A high-priority drain on a shared link.**
   - *Toy:* an urgent 1 kHz control topic and a bulk point-cloud stream share one link. D4 rule 3 places the
     drain at the urgency of its most urgent consumer, so the bulk traffic is now drained at control priority,
     at the link's full rate.
   - *Flaw:* an item placed above its owner's criticality carries all its traffic up with it, and the urgent
     items suffer the bulk stream's interference.
   - *Rule:* an item placed above the criticality of some of its consumers must run under a **budget**: a
     sporadic or deferrable server with a stated capacity and period, charged as that server (RFC-0150
     S7.R2). Without a stated budget it is charged at its full arrival rate, which the report names as the
     interference that sank the urgent bounds. Where the transport can separate streams (a session or socket
     per stream), separate drain items are preferred to a budget.

6. **A job that suspends.**
   - *Toy:* a callback calls a service and waits for the reply, or a socket write blocks on a full send
     buffer.
   - *Flaw:* a worker thread is analysed as a run-to-completion server. A suspended job either holds the
     worker thread idle (if the dispatcher waits) or lets others overtake it (if it yields), and both break the
     model.
   - *Also:* two worker threads that wait on each other (an item on each calls a service served by the other)
     deadlock. That holds whether or not the waits are on one level.
   - *Rule:* premise **P-nosuspend**: an item's job never suspends. A wait is split into two items joined by
     an edge (the request, and the reply as a `triggered` item). A blocking call inside an item is refused at
     build time where the graph shows it (D3, #6833) and at run time otherwise. A write that can block on I/O
     is `rmw-lock-io`, as today.

7. **Foreign execution contexts nano-ros does not control.**
   - *Toy:* a driver defers its receive work to Zephyr's shared system workqueue, which also runs other
     drivers' work. Or lwIP's `tcpip_thread` runs every socket's work in arrival order.
   - *Flaw:* D8 assumes the mapping can be chosen. A foreign context's priority is fixed, and its internal
     order among other owners' work is unknown.
   - *Rule:* a foreign context is part of the mapping but **pinned**, not derivable. Its items are analysed
     with FIFO order among themselves (the worst case when the order is unknown) unless its owner states
     otherwise, and every item sharing it, whoever's, is in the table under P-closed.

8. **Locks nobody listed.**
   - *Toy:* two items on different worker threads both allocate from the heap, and the allocator takes a
     lock (#6768's `malloc` lock). Or lwIP's core lock is taken by both the stack thread and an application
     socket call.
   - *Flaw:* the blocking term counts only the executor lock and the RMW's stated locks. A foreign lock
     causes unbounded priority inversion with no term.
   - *Rule:* P-closed covers **locks** as well as items: every lock an item can take, allocator and stack
     locks included, is a resource in the table with its holders and its protocol. An item that calls into
     code with an unlisted lock gets the gap `unlisted-lock`, naming the call. A lock with no protocol is
     Unanalysable, as RFC-0150 S7.R5 rules for RMW locks.

9. **Threads created after boot.**
   - *Toy:* Cyclone DDS starts its receive threads when the participant is created, and a driver starts a
     thread on first link-up, both after any check "at boot" has passed.
   - *Flaw:* a single comparison at boot misses them, so P-closed would be checked at the wrong time.
   - *Rule:* the comparison runs when the init phase is sealed (RFC-0150 S1.R16), not at the first
     instruction. After the seal, the RTOS's thread-create hook (FreeRTOS `traceTASK_CREATE`, Zephyr's
     thread-create hook, ThreadX's notify) checks every new thread against the table. An unlisted creation
     faults a safety image and is reported on any other.

10. **Modes.**
    - *Toy:* a lifecycle node's callbacks exist only while it is active, and a degraded mode adds a
      fallback controller.
    - *Flaw:* one item table with every item always present over-charges, and one with only the nominal set
      under-charges the transition.
    - *Rule:* the table is **per mode** (RFC-0151 D16). Each mode is analysed as a closed world of its own,
      and a mode change is analysed as a transition: the outgoing mode's pending jobs plus the incoming
      mode's releases, for one transition window. A mode the build cannot enumerate is a gap.

11. **Cross-core triggering.**
    - *Toy:* a transport read on core 0 readies a subscription placed on core 1.
    - *Flaw:* the hand-off cost differs from an on-core edge: an inter-processor interrupt, and the consumer
      core's scheduling.
    - *Rule:* a cross-core edge is charged the IPI as an `interrupt` item on the receiving core, released by
      the producer's arrivals. Until a board states its IPI cost, the edge is the gap `kernel-overhead`, as
      RFC-0150 S7 rules today.

12. **A producer and its sampled reader released together (L4's #6866).**
    - *Toy:* two 10 ms timers in two nodes. Timer A publishes on `/x`. Timer B reads `/x` with `buffer:
      latest`. They release at the same instants. Whenever B was registered first, B runs first and reads the
      sample A wrote 10 ms earlier. Ordering by rank, then registration (139's fix), does not help, and only a
      rank set by hand makes it right.
    - *Flaw:* the order among items released together comes from registration, an accident of code. The
      user's direction is to schedule from causal chains, and a hand-set rank is exactly the ad-hoc design
      that direction removes.
    - *Rule, precedence from data-flow edges:* when a producer and a consumer joined by a data-flow edge
      (D3) can be released at the same instant, the producer runs first. No author sets a rank for it:
      - **same worker thread:** the dispatch order among co-released items follows the data-flow edges'
        topological order, and rank or registration order only breaks ties between unrelated items;
      - **different worker threads on one core:** the derived mapping (D8) gives the producer's worker
        thread the higher priority, or co-locates the two;
      - **different cores**, where no ordering can be enforced: the derivation either sets the consumer's
        release phase after the producer's bound (phase = R⁺ of the producer, a time-triggered offset), or
        leaves the hop as M2 and the report names the extra period it costs.

      A data-flow **cycle** among co-released items has no topological order, so the build cuts it, and no
      author sets a rank for it. Every such cycle holds a sampled edge (an all-triggering one is refused
      under case 1), and the cut always falls on one:
      - **a loop chain is declared on the cycle** (D9): walking the ring from the publisher of the chain's
        topic X, the cut is the last sampled edge before the walk returns to X. Every other co-released
        pair on the ring is ordered topologically from X;
      - **no loop chain is declared**: the same walk, from the cycle's item with the lowest item key (D6);
      - **two loop chains on one cycle disagree**: the cut of the chain with the least slack wins, and the
        report names the age that cut adds to the other chain.

      The build reports which edge it cut and the M2 that edge pays. A loop chain's latency depends on the
      cut, so RFC-0154 D8's certificate records the cut it was computed under. An authored rank that
      contradicts a precedence is honoured for that fact, and reported with the age it adds (as
      `placement_is_unauthored` rules).
    - *Evidence (L4, measured on #6873, which runs a same-session message ahead of a later timer in rank, then
      registration, order):*
      | Case | Median age |
      | --- | --- |
      | producer registered first | 0.00 ms |
      | consumer registered first | 9.96 ms |
      | consumer first, producer given a higher rank by hand | 0.00 ms |
      | control, before #6873 | 10.10 ms |

      So order alone decides the age, and a hand-set rank is the only lever today. L4 could not use even that
      in its real image:
      - criticality cannot be set on an included node from a test launch contract;
      - rank is seeded only under a derived schedule (`group_tasks` in `system.toml` plus a `callback_group`
        in code), and the Rust group is not seen on the C++ entry road (#6693);
      - in the real `safety_floor` bringup both nodes derive ASIL_D/high, so their ranks tie and launch order
        decides.

      Derived precedence is therefore the only lever that works in a real image, which is why this rule
      exists.
    - *Analysis:* under the premise **P-precedence** (the runtime dispatches co-released items in the order
      the table states, pinned by a test that releases both together with each registration order), a
      same-period sampled hop with precedence costs the producer's response, not an extra period. Without
      the premise, the hop stays M2.

### D11 — Hardware primitives, and the mapping onto them

The user's direction of 2026-12-16 (on #6848): the software primitives of D0 map onto the hardware's own
primitives, and the mapping is explicit. Every hardware fact below is stated by the board (its descriptor and
timing profile, RFC-0151 D9 and RFC-0012). An unstated one is a gap naming the board key, never a default.

| Software primitive (D0) | Hardware primitive | What the board states | How the analysis uses it |
| --- | --- | --- | --- |
| worker thread | a **core**, through the RTOS's thread priority | core count; the RTOS's priority count; which cores the RTOS may schedule | D8's mapping is onto (core, priority) pairs within those limits |
| interrupt context | an **interrupt line** on the interrupt controller (NVIC, GIC, PLIC), with a hardware priority and, where the controller has one, a preemption group | the line, its priority, the priority bits implemented, the preemption grouping, which priorities may call the RTOS (`configMAX_SYSCALL_INTERRUPT_PRIORITY` and its equivalents) | `interrupt` items are ordered by hardware priority above every worker thread; an ISR that signals a worker thread must sit at an RTOS-callable priority, or the mapping is refused |
| periodic release | a **hardware timer**: the kernel tick (SysTick, the architected timer) or a tickless one-shot compare | tick period or timer resolution; how many hardware timers the RTOS multiplexes | the tick term in J (RFC-0150 S7); a release is late by at most one tick or one resolution step |
| event from a device | an **interrupt request**: NIC receive or transmit done, CAN frame received, UART FIFO threshold, DMA transfer complete | each source's worst-case arrival bound, from the device (frame rate at the link's speed, CAN bit rate) | the `interrupt` item's arrival curve, and the drain it triggers (D10 case 4) |
| event across cores | an **inter-processor interrupt** or a hardware **mailbox or doorbell** (MU, IVC) | its cost and latency | the IPI item of D10 case 11 |
| lock | a **critical section that masks interrupts**, an exclusive-access **spinlock** (LDREX/STREX, AMO), or a **hardware semaphore** across cores | the longest interrupt-masked section of the RTOS and of each driver; the spinlock's protocol | see case 13 below |
| buffer | a **hardware FIFO or descriptor ring** (NIC RX ring, CAN mailboxes, UART FIFO) | its depth, in frames or bytes | see case 14 below |
| memory | **SRAM banks, tightly coupled memory, caches**, under an **MPU or MMU** | sizes, which bank holds which stacks and pools, cache sizes | D9's stack and heap checks are per memory region, not per image |
| data movement | **DMA engines** and the **bus** they share with the cores | bus bandwidth, and the DMA's worst-case cycle stealing per core | see case 15 below |
| idle | **sleep states** (WFI, deeper low-power modes) | the wake-up latency of each state the image enables | see case 16 below |
| execution cost | the **core's pipeline and FPU** | whether FPU context is saved eagerly or lazily, and its cost | added to o_cs for an item that uses the FPU |

The four hardware facts that most often break a naive analysis are cases 13–16 of D10's kind:

13. **Interrupts masked by software.**
    - *Toy:* the RTOS's critical section, or a driver's, disables interrupts for 40 µs, and an urgent CAN
      receive ISR waits for it.
    - *Rule:* the longest interrupt-masked section reachable on a core is a **blocking term for every
      `interrupt` item** on that core below the mask level. It is stated by the RTOS port and each driver, and
      unstated means a gap. A worker-thread lock implemented by masking interrupts is charged as that blocking
      too, not as an ordinary lock.

14. **A hardware buffer that overflows before the drain runs.**
    - *Toy:* a NIC receive ring of 8 descriptors, with frames arriving every 12 µs at line rate. If the drain's
      response time exceeds 96 µs, frames are dropped by the hardware, which no software counter sees.
    - *Rule:* every device buffer gives a **deadline to its drain**: depth × the minimum inter-arrival of what
      fills it. The drain item gets that implicit deadline, and a miss is reported as hardware loss on that
      stream (RFC-0150 §6, a loss budget), never as silence.

15. **DMA and bus contention on multi-core.**
    - *Toy:* core 1 runs a camera DMA into shared SRAM while core 0 runs a control loop whose cost was measured
      on an idle bus.
    - *Rule:* a cost measured with no other bus master active holds only under that condition (RFC-0150 S7,
      "the conditions of the run that measured it"). On a board with other bus masters, an item's cost is the
      measured cost plus the board's stated **memory-interference bound** for the masters that can be active;
      unstated, it is the gap `memory-interference` on every item of a multi-master core.

16. **Sleep and wake-up latency.**
    - *Toy:* an idle core enters a deep sleep state whose exit takes 200 µs, and the next release is a 1 kHz
      control timer.
    - *Rule:* each enabled sleep state adds its **exit latency to the release jitter** of every item whose
      release can find the core asleep. The image enables only the states whose latency every deadline on
      that core tolerates, and the derivation (D8) may disable a state to meet a deadline, reporting that it
      did.

**Who states the hardware facts.** The board states each one. The analysis never infers a hardware fact from a
chip name. A fact the board measures (the masked-section length, the memory interference, the wake latency)
carries its evidence class like any cost (D9).

### D12 — Known real-time failures, checked against this design

At the user's direction (2026-12-16), each documented failure below is restated in D0's primitives, and the
design is checked for whether it could suffer the same failure. Where it could, the rule that prevents it is
named. If a rule is new, it is part of this RFC.

| Case | What failed, in D0's terms | Would this design suffer it? | Rule |
| --- | --- | --- | --- |
| **Mars Pathfinder (1997)**: a low-priority task held a VxWorks mutex, a medium-priority task preempted it, and a high-priority bus task missed its deadline; the watchdog reset the craft. Priority inheritance was an option on that mutex, and it was off. | a lock with no protocol; the protocol existed but was not enabled | Only if a lock's protocol is taken from a declaration rather than from the lock as created. | Locks need a stated protocol (RFC-0150 S7.R5), and P-closed covers foreign locks (D10 case 8). **New:** the protocol is read from the lock as the runtime creates it (the mutex attributes), not from a declaration, per D6's rule that premises are tested against the build's own predicate. |
| **Apollo 11 (1969)**: the guidance computer's 1202/1201 alarms. A radar switch setting left an interface stealing cycles that no load estimate included, the executive ran out of job slots, and restarts that shed low-priority work kept the landing going. | interrupt or cycle-stealing load not in the table; capacity exhaustion; overload handling | Yes, without policing: a device configured differently from its row produces releases P-closed does not see, because the source *is* listed, only its rate is wrong. | **New: every sporadic and interrupt release model is policed at run time.** A per-source arrival monitor counts releases against the stated arrival curve, as the contract's rate monitors do for topics. A violation is a fault with a stated reaction, such as shedding by criticality, never silent. Slot capacity is checked at build time (D7). |
| **Toyota electronic throttle (Bookout v. Toyota, 2013; expert reports by Barr and Koopman)**: one task carried most of the control functions; stack use was high, with recursion; and a task could die without the watchdog noticing, because the watchdog was not serviced by the tasks it should have supervised. | a catch-all worker; stack exhaustion; an execution context that dies unsupervised | Today, yes: the boot level is exactly such a catch-all (#6820 map). Under this design, the catch-all is removed (D4, D8). | Stack per worker thread is a measured peak, checked against its memory region (D9, D11). **New: liveness is supervised per worker thread and per safety item**, and the hardware watchdog is fed only by a supervisor that has seen every supervised item alive within its window, never by a timer interrupt alone. A worker thread that dies is a P-closed violation at run time. |
| **Patriot battery, Dhahran (1991)**: time was kept in tenths of a second in a 24-bit register, and the truncation error grew with uptime to about 0.34 s after 100 hours. **Boeing 787 generator control (FAA AD 2015-09-07)**: a counter overflowed after about 248 days of continuous power. | a clock representation whose error or wrap depends on uptime | Only if a time value can drift or wrap within the mission. | **New: every time value is a monotonic 64-bit count with a stated unit**, and the build checks that the wrap horizon exceeds the stated mission time. Periodic releases are computed on an absolute grid, never re-armed relative to the last release (#6820's tick test pins this). One test starts the clock near its wrap. |
| **ROS 2 executors (Casini et al., ECRTS 2019; Blass et al., RTAS 2021)**: the default executor collects ready callbacks at a polling point and serves them in a fixed order by kind rather than by priority. A callback that becomes ready just after the snapshot waits a whole processing window, and the order causes priority inversion. | a dispatch order that is not stated; snapshot semantics | Only if the dispatch order and the snapshot are left implicit. | D8 requires a stated dispatch order and P-order, and RFC-0150 S7 charges the extra pass a snapshot causes. **New:** whether a worker thread snapshots readiness, or rechecks it per item, is part of the dispatch-order premise, with a test. |
| **CAN schedulability analysis, refuted and revised (Davis, Burns, Bril and Lukkien, 2007)**: the widely used analysis assumed the first frame in a busy period was the worst, which is false for non-preemptive transmission, and it was optimistic for 13 years. | an analysis bug, not a runtime bug | Possibly: any analysis can be wrong in this way. | RFC-0150 S7 already uses the full busy period. **New: D13's adversarial search** checks the implementation against an independent model, and RFC-0154's Lean proofs check the algorithms. |
| **Self-suspension analyses (Chen et al., "Many suspensions, many problems", 2019)**: several published response-time analyses for tasks that suspend were shown to be unsound. | a job that suspends | No: P-nosuspend forbids suspension, and a wait becomes two items (D10 case 6). | None new. |
| **Scheduling anomalies (Graham, 1969; sustainability, Baruah and Burns, 2006)**: a job finishing *earlier*, or an extra processor, can make a schedule *worse* under non-preemptive or global scheduling. | an analysis that is not sustainable | Possibly: worker threads are non-preemptive servers. | Scheduling is partitioned (D8), never global. **New:** the analysis must be sustainable in execution time, period and jitter, and D13 tests that as a metamorphic property. An anomaly found is a soundness bug. |
| **Receive livelock (Mogul and Ramakrishnan, 1997)**: under a flood of received packets, interrupt handling consumed the CPU and useful throughput fell to zero. | an `interrupt` item whose rate is the link's | Yes, if the drain's interrupt runs at line rate with nothing to limit it. | D11 charges interrupt items at their arrival curve, so the analysis sees it. **New:** a device interrupt whose stated curve the core cannot absorb must be rate-limited in hardware or switched to polling (a budgeted `transport` item) by the board, and the policing rule above applies. |
| **Spirit rover (2004)**: the flash file system's directory grew until memory ran out, and the rover reset repeatedly. | memory use that grows with time, not with load | Only if allocation is allowed after the init phase. | D9 checks static sizes. **New:** a safety image allocates nothing after the seal (RFC-0150 S1.R16), except from statically sized pools whose bound the sizing descriptor states. Growth beyond a pool is a refusal at the call, never a reset. |
| **Simulated or ROS time jumps**: a monitor that measures on a clock that can jump (simulated time, a set wall clock) reports false violations or misses real ones. | a release or a monitor on the wrong clock | Only if timing uses a settable clock. | **New:** releases, monitors and every bound use the monotonic clock only. ROS time is data, never a timebase. |

### D13 — Adversarial verification: guided search for counterexamples

The user's direction: issues should be found systematically, in the style of a guided fuzzer in security
analysis, not only by review. The design gets an adversary with a stated threat model, oracles that decide what
counts as a finding, and a search that is guided toward findings.

**The adversary's power.** The adversary may choose anything the stated model permits, and nothing else:
- release times within each item's arrival curve: offsets, jitter at its extremes, bursts at their maximum;
- execution times anywhere in [0, the stated cost], since a shorter job can be the worst case under
  anomalies;
- message sizes up to their bound, and link traffic up to the stated rate, including other traffic;
- lock acquisition timing, interrupt arrivals within their curves, and threads created within the table.

For premise testing, the adversary also gets one extra power: removing or falsifying exactly one stated fact or
premise.

**Oracles.** A finding is any of:
1. **Soundness:** a run within the model where an item's response time, a chain's latency or data age, or a
   resource exceeds the bound the analysis claimed.
2. **Honest gaps:** with one fact removed, the analysis still says Bounded, where it must report the gap or a
   refusal.
3. **Sustainability (metamorphic):** improving a parameter (a smaller cost, a longer period, less jitter, one
   item fewer) makes some bound larger.
4. **Conformance:** the runtime's dispatch trace contradicts the item table or a premise: an unlisted thread,
   a wake with no source, an item not dispatched next under P-order, or a lock held across items.

**Two engines.**
- **A discrete-event simulator of D0–D11's and D17's semantics** (the four realizations, R4's priority
  raise, preemption thresholds, and equal-priority time slicing where the target has it on), small and
  deterministic, which runs millions of
  schedules per minute. It is the search engine and the independent model the analysis is checked against.
  It shares the item table with the analysis and nothing else, so a bug in the analysis is not copied into
  it.
- **The real runtime**, on the host and under QEMU with `-icount` for deterministic timing, which replays
  every counterexample the simulator finds. It is the conformance oracle's source of traces.

**Guidance.** The search is a fuzzer, not a random walk:
- **seeds:** the critical instant (synchronous release with maximum jitter), every D10 and D12 case as a toy
  image, and every past counterexample;
- **generation:** item graphs, mappings and hardware facts are drawn from D2, D3, D8 and D11's grammars;
- **fitness:** the ratio of observed to claimed bound, so the search climbs toward a violation;
- **coverage:** which terms and branches of the analysis took part in a verdict (blocking, intra-worker
  interference, inherited jitter, a budget, a refusal path), so the search keeps finding new paths;
- **mutation:** release offsets, execution times (toward 0 and toward the bound), mappings (merge, split, move),
  priorities, and removing one premise.

**Shrinking.** A finding is reduced to a minimal image, with the fewest items, edges and releases that still
violate, as property-based testing does. `proptest` is already a dependency of `nros-orchestration-ir` and
`nros-rt-ir`.

**From finding to rule.**
- Every minimal counterexample becomes a committed regression test: a golden image plus its expected verdict.
- If it reveals a class of failure rather than one bug, it also becomes a case in D10 or D12, with the rule
  that prevents it.

**Where it runs.**
- A short, fixed-seed search runs on every pull request that touches the analysis or the runtime's dispatch.
- A long search runs nightly.
- Its corpus is kept, so coverage only grows.

The proofs of RFC-0154 D8 cover the algorithms; this search covers the implementation and the premises the
proofs assume.

### D14 — Timing evidence and practical guarantees

The user's question (2026-12-16): WCET is pessimistic, and the tools that compute it are mostly paid, so which
metrics are more practical? This decision answers it. A bound is only as good as the costs under it, so the
design states what kind of cost each guarantee uses, and offers guarantees that do not need a true worst case.

**The evidence scale already exists** (`nros-orchestration-ir` `Evidence`, RFC-0150 §6.7), weakest first:
`Declared`, `Derived`, `Tested`, `Measured` (observed on the target, with a stated margin over the largest
observation), `Probabilistic` (a pWCET at a stated exceedance probability), `Static` (a bound from static
analysis of the binary). A verdict carries the weakest evidence it used. This decision says what each level
must record, and what each one can support.

**1. `Measured` records how it was measured.**
- An observed high-water mark is only as good as the runs behind it.
- So a measured cost also states:
  - the margin applied;
  - the number of runs;
  - the coverage those runs achieved over the item's code (branch coverage on the target, or path coverage
    where the build can report it);
  - the conditions: the other bus masters active, the cache state, the load (RFC-0150 S7 already requires
    conditions for overheads).
- A measured cost with no coverage is reported as such. This is the common industrial practice, and it is
  auditable even though it proves nothing.

**2. Two costs per item, for mixed criticality** (Vestal 2007; Baruah, Burns and Davis, "adaptive mixed
criticality", 2011).
- Every item has a **nominal cost**, normally `Measured`.
- A safety item also has a **conservative cost**: `Static` where a static tool supports the target, or the
  nominal cost under a stated, larger margin, or `Probabilistic` at a stated exceedance.
- The analysis checks two scenarios:
  - **nominal:** every item at its nominal cost; every bound holds;
  - **overrun:** some item exceeds its nominal cost. Every item of lower criticality is then shed, and the
    safety items, at their conservative costs, must still meet their deadlines.
- Run-time budget monitors detect the overrun and trigger the shedding (D12's Apollo rule).
- Pessimism is paid only on the few items that need it, not on the whole image.

**3. Detection-time guarantees.**
- Where even a conservative cost is unavailable, a safety requirement can be met by detection and reaction
  instead of prevention, in the style of ISO 26262's fault-tolerant time interval.
- Every item's execution and response are budgeted and monitored at run time, and the guarantee is: **either
  the bound holds, or the overrun is detected within D and the stated reaction completes within D + R(reaction)**.
- D depends only on the monitor's period and cost, and R(reaction) on the reaction chain's own bound (D9 level
  2, fault-triggered).
- This needs no worst-case cost for the monitored item, only for the monitor and the reaction, which are small.
- Whether a safety image may rely on it is Q7.

**4. Static analysis is optional, per board.**
- Where the core is simple (in-order, with little or no cache: most Cortex-M0 to M4 parts), static bounds are
  close to the measured ones, and open-source academic tools cover some of them:
  - OTAWA (IRIT, LGPL, with ARM support);
  - Heptane (IRISA);
  - SWEET (Mälardalen).
- The commercial tools (AbsInt aiT, Rapita RapiTime) are never required.
- A board states whether a static tool is supported, and which one. Static analysis needs loop bounds, so the
  measurement harness also records the largest loop counts it saw, as a starting point an author confirms.

**5. Probabilistic bounds are evidence, not proof.**
- Measurement-based probabilistic timing analysis fits an extreme-value distribution to many measured costs
  and reports a cost exceeded with probability below a stated value per run. The open-source framework
  Chronovise does this.
- It is tighter than static analysis, but valid only if the measurements are representative and close to
  independent, which the literature still debates (Davis and Cucu-Grosjean's 2019 survey).
- A `Probabilistic` cost records its exceedance probability and its fit diagnostics, and a guarantee built on
  it says "with probability at least 1 − p per run".

**6. Weakly-hard contracts for control.**
- A control loop often tolerates an occasional late cycle. A contract may state **(m, k)**: at most m deadline
  misses in any k consecutive releases (Bernat, Burns and Llamosí 2001).
- The analysis then uses typical costs and bounds the rare overload as misses (typical worst-case analysis,
  Quinton et al.). The open-source pyCPA toolkit implements related analyses.
- A weakly-hard verdict reports m and k achieved, never a hard bound it does not have.

**7. Observed distributions are reported beside bounds, never instead of them.**
- From run-time traces: the 99th and 99.9th percentile of response time and end-to-end latency, the
  deadline-miss rate, and the slack.
- They are labelled as observations, with their run conditions, and are used for tuning and acceptance. They
  never turn a gap into a bound.

**The guarantee a report states**, per item and chain, is one of:
- **hard**, at a named evidence level;
- **hard under nominal costs, with safety items guaranteed under overrun** (2);
- **detected within D, with the reaction completed within D + R** (3);
- **probabilistic**, at 1 − p (5);
- **weakly-hard**, (m, k) (6);
- **unanalysed**, with its missing facts.

Each guarantee names its kind, and the user's acceptance rule for a safety image (RFC-0151 Q8) decides which
kinds count.

### D15 — Which repository owns what (the RFC-0151 D12 split, applied to items)

RFC-0151 D12 (ruled 2026-12-11) splits the real-time compiler three ways:
- **ros-launch-manifest (rlm)** owns what is runtime- and platform-agnostic: the System IR (L1), the Timing
  IR (L2), the response-time arithmetic once it settles, the `Diagnostic` type and the guarantee vocabulary.
- **nano-ros** owns the RTOS realization: L3 dispatch and L4 realized.
- **play_launch** owns the Linux realization.

Items follow the same line. A fact a ROS system has whatever it runs on is rlm's. A fact about how a realizer
runs it is the realizer's.

| Piece | Owner | Why |
| --- | --- | --- |
| The item **vocabulary**: D0's primitives, D1's kinds, D2's release grammar (`periodic`, `sporadic` with `max_gap`, `triggered` with `merge` and `count`, `once`, `absent`), D3's two edge relations and reads, the `(m, k)` and guarantee kinds of D14 | rlm, as part of L2 | A Linux realizer runs callbacks, monitors, parameter and lifecycle services and transports too, so it needs the same words. Proposed jointly with play_launch, as D12 point 11 requires |
| **Component items and their facts**: callbacks, ticks, their release models, merges, chains, deadlines, `(m, k)` contracts, monitors and reactions as the contract states them | rlm (L1/L2), from the contract | They come from the contract and the launch tree, which rlm already owns |
| **System items a realizer adds**: the transport `drive`, C_turn, chores, worker threads, `driver`, `interrupt` and `foreign` items | each realizer (nano-ros L3/L4) | They exist only because of how this runtime and this RTOS run the system. play_launch has different ones (a Linux executor thread, the kernel's softirqs) |
| The **mapping** onto worker threads and cores (D8), and **precedence** (D10 case 12) | each realizer, from rlm's chains | The chains are shared; the dispatch order and priorities that realize precedence are the realizer's |
| **Hardware facts** (D11) and the closed-world check (P-closed) | nano-ros (the board record) | RFC-0151 D12: target facts are each realizer's own record, with a shared term list in rlm |
| **Premise names** (P-closed, P-order, P-precedence, P-wake, P-nosuspend, P-lock, P-group) | the term list in rlm; how each is checked is the realizer's | A bound reads the same everywhere, and each realizer says how its runtime meets each premise |
| The **simulator** (D13) | nano-ros first, as the arithmetic was (D12 point 1); its L2-level core moves to rlm once it settles | The arithmetic's independent oracle belongs beside the arithmetic |
| The **item table** file (D6) | each realizer writes it | It holds L3 facts. Its L2 part is rlm's model, read, never copied |

**What goes to rlm as a proposal**, through the path-override-then-tag-bump route (D12 point 10), and signed
off by both realizers:
1. D2's grammar, including `max_gap`, `once`, `merge`, `count`;
2. D3's read kinds (`triggering`, `sampled { latest | queue }`; nano-ros's `InputKind` is the model). **Taken in
   rlm v0.3.50**, as one proposal with rlm design issue 65's path-level `reads:`. The kind is spelled
   `sampled: true` with `buffer: latest | queue` on the subscription, because the cache is one per
   subscription. This proposal did not wait for the item key (#6879): `reads:` names subscriptions and paths,
   and the item key maps each path to its callback item later;
3. the `(m, k)` contract and D14's guarantee kinds;
4. the premise term list.

Until rlm takes them, nano-ros keeps them in its own overlay (`nros.toml`, RFC-0060's amendment), and the
report marks each as "nano-ros extension, proposed to rlm".

### D16 — Resolutions of the questions the draft left open

The user asked (2026-12-16) that the open design questions be settled, studying ROS sources and related work.
This section records each answer and the source that informed it. Sources read for it:
- rclcpp (Humble) and rclc (Humble), cloned and read;
- PiCAS's rclcpp fork (`rtenlab/ros2-picas`, RTAS 2021);
- the vendored FreeRTOS, ThreadX and NuttX kernels, and Zephyr v3.7 (the survey in point 5);
- the literature cited per point.

**1. Levels, ranks and worker threads: one vocabulary.**
- A **worker thread** (D8) is the realized thing: an execution context with fixed priority, affinity and stack.
- A **level** is a worker thread's priority band, as RFC-0079 allocates it. RFC-0150's within-level **rank** is
  the dispatch order among a worker thread's items (D8), with data-flow precedence first (D10 case 12).
- Today's "one level, one worker thread" is the starting mapping (migration step 10). RFC-0079's allocation
  stays the priority allocator, and D8's derivation feeds it the worker threads to rank.
- Nothing is renamed in code until the mapping step. The RFC uses "worker thread" for the realized context
  and "level" only for a priority band.

**2. The mapping algorithm (D8).** Grounded in PiCAS (Choi, Xiang and Kim, RTAS 2021), which made the same
three moves for rclcpp: priority-driven dispatch inside an executor, chain-aware priorities, and allocation of
executors to cores. Its fork adds a callback priority to rclcpp's dispatch (`executor.cpp`,
`get_next_ready_executable`, which otherwise serves timers, then subscriptions, then services, then clients,
by kind). The derivation is:
1. **Chain order.** Rank chains by deadline, then criticality. A chain's items get priorities so that:
   - on a **triggering** edge, a consumer is not below its producer: PiCAS's rule, so that downstream work
     runs as soon as its input exists instead of queueing behind unrelated work;
   - on a **sampled** co-released edge, the producer is dispatched first (D10 case 12).
2. **Choose realizations and group.** Superseded by D17's algorithm: start fully separated (R1), then merge
   to the board's resources (R3, R4 or R2), refusing where no mapping keeps every guarantee. Steps 3–5 below
   are its placement, priority and check steps.
3. **Place worker threads on cores.** Worst-fit decreasing by utilization, as PiCAS does, so per-core load
   stays balanced. Items that share data through a mutually exclusive group are kept on one core.
4. **Allocate priorities** by RFC-0079 (Audsley's optimal priority assignment where the test is OPA-compatible,
   deadline-monotonic otherwise).
5. **Check** with the full fixed point (D9). If it fails, split the worker thread with the worst slack and
   go back to step 3. **Termination:** each split increases the number of worker threads, which is bounded by
   the item count and by the RTOS's thread limit (D11), so the loop ends with either a feasible mapping or a
   report naming the resource or deadline that failed.

This is a heuristic, and the analysis never trusts it: the verdict comes from step 5 on the final mapping.
A per-target pin wins per fact (D8), and never from user code (D17).

**3. Mode changes.**
- Each mode is a closed world of its own (D10 case 10).
- For transitions, the design adopts a **synchronous protocol with periodicity**, in the classification of
  Real and Crespo ("Mode change protocols for real-time systems: a survey and a new proposal", Real-Time
  Systems 26(2), 2004): new-mode items start only once the old mode's discarded items have finished, and
  unchanged items keep their period across the change. Their minimum-single-offset proposal is of this kind,
  and the choice among such protocols is left to the implementing step. In outline:
  1. at a mode-change request, items of the old mode that are not kept finish their current job;
  2. new items start only after their release offset in the new mode;
  3. kept items continue with their period unchanged.
- The **transition window** is bounded by the longest response of an old-mode item that is not kept. The
  analysis checks the old mode's pending jobs plus the new mode's releases inside that window as one extra
  scenario.
- Lifecycle transitions are mode changes. A lifecycle node's callbacks exist only in the modes where it is
  active, and the transition callbacks themselves are `service` items of the boot worker thread.
- Start-up is its own mode, holding `once` items (D2) and the set-up reconciles (D1), and it ends at the seal
  (RFC-0150 S1.R16). A mode whose items the build cannot enumerate is a gap.

**4. Best-case response times (R⁻).**
- R⁻ is sound only as a lower bound. An observed minimum is not one, because a run can always be faster.
- **Default:** R⁻ = 0, giving J + R⁺, which is sound.
- **Where a best-case cost C⁻ is stated** (by static analysis, `Static` evidence): Redell and Sanfridson's exact
  best-case response time for fixed priorities ("Exact best-case response time analysis of fixed priority
  scheduled tasks", ECRTS 2002) gives R⁻ ≥ C⁻ plus the least interference.
- **Measured best cases never tighten jitter.** They are reported as observations only.

**5. RTOS facilities, checked against the kernels.**

Sources: the vendored FreeRTOS, ThreadX and NuttX kernels and Zephyr v3.7.2, read for this RFC. The
spot-checked citations are Zephyr `kernel/mutex.c:255-273` and FreeRTOS `queue.c:1042`. The full table, with
file:line for every cell, is in the survey on #6848 (comment 7759168351).

| Needed by | FreeRTOS | Zephyr 3.7 | NuttX | ThreadX |
| --- | --- | --- | --- | --- |
| P-closed, enumerate threads | `uxTaskGetSystemState` (`configUSE_TRACE_FACILITY`); **no entry function** | `k_thread_foreach` (+ `THREAD_MONITOR`, `THREAD_STACK_INFO`) | `nxsched_foreach` | the `_tx_thread_created_ptr` list |
| P-closed after the seal, create hook | `traceTASK_CREATE`, a compile-time macro | `sys_trace_thread_create` (`TRACING_USER`) | `sched_note_start` (`SCHED_INSTRUMENTATION`) | `TX_THREAD_CREATE_EXTENSION`, a compile-time macro |
| D11, interrupt list and ceiling | no list; ceiling `configMAX_SYSCALL_INTERRUPT_PRIORITY` | handler table and `irq_is_enabled`; no priority read-back | `irq_foreach` (attached only) | none |
| D11 case 13, longest masked section | not measured | not measured | **measured**: `SCHED_CRITMONITOR` | not measured |
| D10 case 5, D14, budgets | none | per-thread time slice with an expiry callback, nearest | **`SCHED_SPORADIC`**, a POSIX sporadic server whose overrun drops priority | none |
| D4.2, lock handoff | wakes the top waiter and yields, but does not hand over ownership | hands over (`k_mutex_unlock`) | hands over with `PRIORITY_INHERITANCE` | hands over with `TX_INHERIT` |
| D14, per-thread cost counters | `configGENERATE_RUN_TIME_STATS` | `k_thread_runtime_stats_get` | `SCHED_CRITMONITOR`, `SCHED_CPULOAD` | `TX_EXECUTION_PROFILE_ENABLE` |

What the design does with it:
- **P-closed is checkable on all four**, behind config switches the board sets. nano-ros owns the configuration
  headers (`FreeRTOSConfig.h`, `tx_user.h`), so it injects the compile-time create hooks.
- **FreeRTOS reports no entry function.** The create hook records the handle, name and stack base into the
  table at creation, and the audit matches on those.
- **Interrupts are stated by the board.** No RTOS lists enabled vectors with their priorities. Where the
  architecture allows (the NVIC priority registers on Cortex-M, the GIC on Cortex-A and R), board code reads
  them back at the seal and compares them with the stated table. Elsewhere the table is stated and unchecked,
  and the report says so.
- **The longest masked section is measured on NuttX** (`SCHED_CRITMONITOR`). On the other three, the board
  wraps the port's critical-section macros with the cycle counter. Where it does not, the value is stated and
  unchecked, at `Declared` evidence.
- **Budgets are enforced by nano-ros for its own items.**
  - A worker thread's items run to completion, so a budget is checked at item boundaries. A transport drain
    checks its remaining budget between frames and yields when it is spent. That is a deferrable server
    realized cooperatively, on every RTOS.
  - For a thread nano-ros does not control, overrun is detected from the per-thread run-time counter by a
    periodic `monitor` item. Detection latency is its period (D14 point 3).
  - NuttX's sporadic server is used where available, and its reaction (a priority drop) is the stated
    reaction.
- **Lock handoff per port:**
  - On Zephyr, NuttX with `PRIORITY_INHERITANCE`, and ThreadX with `TX_INHERIT` (read from the created mutex,
    D12's Pathfinder rule), unlock hands the lock to the top waiter.
  - On FreeRTOS, unlock wakes the top waiter and yields. A same-core waiter of higher priority therefore runs
    and takes the lock before the releaser continues, which is equivalent to handoff. Any other waiter can
    lose the race, so handoff is `none` for it.
  - Each port's handoff premise states exactly this, and the analysis follows it (#6820's addendum).

**6. Logical execution time as an option.**
- rclc already implements LET semantics (`rclc_executor_set_semantics(…, LET)`: read every input at the start of
  the period, then run, `rclc/executor.h`).
- An item may state `let: true` in the contract. Its inputs are sampled at its release and its outputs
  published at its deadline, so its data age and latency are fixed by the contract, not by response times.
  That trades latency for determinism, and the chain composition is the LET form.
- Not the default. Offered where a control loop wants a fixed sampling delay.

**7. Facts nobody yet knows how to obtain.** Each has a measurement path, using free tools:
- **Costs of foreign threads** (lwIP, NetX Duo, Cyclone DDS): per-thread runtime counters (point 5) during the
  same measurement runs as nano-ros's own items, reported as `Measured` with the run's coverage of that code.
- **Interrupt-masking lengths:** instrument the RTOS's enter and exit critical hooks with the core's cycle
  counter (DWT on Cortex-M), where the kernel has hooks (point 5). Report the maximum, with run conditions.
- **Bus interference:** a board measures it with a memory-bound antagonist on the other masters, as the
  measurement-based multicore literature does. Unstated means a gap (D11 case 15).
- **Wake-up latency:** measured from a timer interrupt to the first instruction of the woken thread, per
  enabled sleep state.
- **Tracing:** where a timeline is needed, use the RTOS's own free tracing (Zephyr's CTF tracing, FreeRTOS trace
  macros, NuttX `sched_note`, ThreadX's event trace). SEGGER SystemView is free for non-commercial use;
  Percepio Tracealyzer is commercial and never required.

**8. The item table's format, and the simulator's semantics.**
- **Format:** the item table is a versioned file beside the SystemModel, written by `nros configure` like the sizing
  descriptor (RFC-0100), and read through one crate. Its key is D6's `(owner, kind, name)`. Its L2 part is a
  reference into rlm's model, never a copy.
- **Simulator semantics:** written as a small formal state machine before the simulator is built
  (migration step 3):
  - per-item states: idle, released, ready, running, done;
  - per worker thread: dispatch by the stated order;
  - per lock: by its protocol;
  - kernel overheads as charged.

  Its executable form is the oracle (D13). Open-source schedule simulators (SimSo, Cheddar, MAST) were
  considered as the oracle and not adopted: none models run-to-completion worker threads with data-flow
  precedence and sampled reads. Their test task sets are used as seeds.

### D17 — Execution contexts are what the RTOS provides

The user's direction of 2026-12-16: the design relies on what the RTOS actually provides. "A worker thread
with fixed attributes" was an assumption, not a requirement, and it may change. This section replaces that
assumption.

**The rule (user, 2026-12-16):** the contract, the launch files and nano-ros user code stay agnostic of the
RTOS. None of them names a thread, a priority, a threshold or a realization. **The mapper derives the
method** from the contract's guarantees and the target's primitives and resources. **Where no method on the
target can make a guarantee, the build refuses**, naming the guarantee and what the target lacks (a
primitive, RAM, a thread slot, a stated fact). A refusal is never answered by weakening the guarantee
silently. D8's mapping now chooses, per group of items, one of the **realizations** below. Each is built
only from primitives the target RTOS has, and each has its own analysis.

**What all four RTOSes provide** (read from the kernels for this RFC, D16 point 5, plus):
- preemptive fixed-priority threads, with the priority set at creation and **changeable at run time**:
  `vTaskPrioritySet` (FreeRTOS `task.h:1190`), `k_thread_priority_set` (Zephyr `kernel.h:847`),
  `tx_thread_priority_change` (ThreadX), `sched_setparam` (NuttX, POSIX);
- a wake primitive (task notification, semaphore, event flags), message queues, and priority-inheriting
  mutexes (with FreeRTOS's no-handoff caveat, D16 point 5);
- an interrupt-priority ceiling.

**What only some provide:**

| Primitive | Where | Use |
| --- | --- | --- |
| **Preemption threshold**: a thread runs at its priority, but only threads above its threshold may preempt it | ThreadX: `tx_thread_create(…, priority, preempt_threshold, …)`, `tx_thread_preemption_change` (`tx_api.h:1763`, `1208`) | a group of items that cannot preempt each other, without sharing a thread |
| **Cooperative priorities**: a thread no other thread can preempt | Zephyr: negative priorities, `K_PRIO_COOP` (`kernel.h:53`, `NUM_COOP_PRIORITIES`) | the same non-preemptive group, at its top band only |
| **EDF among equal priorities** | Zephyr: `CONFIG_SCHED_DEADLINE`, `k_thread_deadline_set` (`kernel.h:883`) | deadline order within one priority band |
| **A sporadic server** | NuttX: `CONFIG_SCHED_SPORADIC` | a budget enforced by the kernel (D16 point 5) |
| **Kernel work queues** | NuttX `SCHED_HPWORK`/`SCHED_LPWORK`; Zephyr `k_work_q` | deferred work already present in the image, which is a `foreign` or `driver` item to account for, not a realization nano-ros chooses |

**Equal-priority behaviour is a target fact, not a default.**
- FreeRTOS time-slices equal-priority tasks by default (`configUSE_TIME_SLICING` defaults to 1,
  `FreeRTOS.h:2750`). Zephyr (`CONFIG_TIMESLICING`), ThreadX (a per-thread time slice) and NuttX (`SCHED_RR`
  with `RR_INTERVAL`) can do the same.
- Two threads at one priority with slicing on interleave at tick boundaries, so neither runs to completion
  relative to the other.
- nano-ros sets this switch in the configuration it owns, and the analysis reads it: either distinct
  priorities, or slicing off (FIFO), or round-robin modelled with its quantum. An unknown setting is a gap.

**The realizations D8 chooses from:**
- **R1. One thread per item.**
  - The item runs in its own RTOS thread at its own priority, released by a wake primitive.
  - *Analysis:* classic preemptive fixed-priority response time analysis (Joseph and Pandya 1986; Audsley
    et al. 1993) with blocking from locks. The tightest of the four: there is no blocking by lower-priority
    items except through locks.
  - *Cost:* a stack and a control block per item, which RAM and the RTOS's thread limit bound.
  - *Precedence (D10 case 12):* the producer gets the higher priority.
- **R2. Items sharing a thread, run to completion.** Today's executor.
  - nano-ros dispatches the items in the stated order (D8). The RTOS sees one thread.
  - *Analysis:* non-preemptive within the thread. An item waits for at most the longest lower-order item
    already running, plus every higher-order item released meanwhile.
  - *Cost:* one stack. The bounds are looser than R1's.
  - *Precedence:* by dispatch order.
- **R3. Threads with a preemption threshold** (ThreadX natively; Zephyr cooperative priorities as the
  special case "threshold = top").
  - Each item keeps its own thread and priority, but items in a group cannot preempt each other.
  - *Analysis:* response time analysis with preemption thresholds (Wang and Saksena, RTCSA 1999). It sits
    between R1 and R2: R2's stack sharing is possible (threads of one non-preemptive group never run
    interleaved) with tighter bounds than R2 for items outside the group.
  - Used only where the RTOS has the primitive. It is never emulated.
- **R4. A shared thread whose priority follows the dispatched item.**
  - Before running an item, the dispatcher sets the thread's priority to the item's priority with the RTOS's
    priority-set call, and sets it back after.
  - This is the dynamic-priority executor analysed for ROS 2 by Arafat et al. ("Response time analysis for
    dynamic priority scheduling in ROS2", DAC 2022, UNVERIFIED citation, to be checked before the RFC is
    marked Stable).
  - *Analysis:* as R2, except that only threads above the item's own priority interfere. **Correction (the
    appendix proof):** another R4 thread that is elevated above an item's priority still finishes the lower item
    it is running first, so each higher release in another R4 thread is charged `C_j + max C_l` over that
    thread's lower items. This is an inheritance-like term that R2 does not have.
  - *Cost:* two priority-set calls per item, measured per board as a kernel overhead (D11).
  - It removes R2's inversion, where a high-priority item waits in a low-priority thread.

**How the mapper chooses** (D8, with nothing from user code):
1. Start from R1 for every item whose deadline R2 would miss, while the board's stated RAM and thread limit
   allow.
2. Group the rest into R2 threads, by the D8 algorithm and D16 point 2.
3. On ThreadX, prefer R3 over R2 for a group.
4. Use R4 where a thread holds items of different priorities, and the measured priority-set cost is below
   the blocking it removes.

5. If some guarantee holds under no realization the target offers, **refuse**. The refusal names the
   guarantee (the item or chain and its deadline), the best bound any realization reached, and what would
   close the gap: for example "R1 would meet it, but the board's thread limit is reached", or "needs a
   preemption threshold, which this RTOS lacks". The same contract on another target may map without
   change.

The resources the mapper may spend (RAM for stacks, the thread limit, the priority range) are **board
facts**, stated by the board record (D11), never by user code. The verdict comes from the analysis of the
chosen realization, never from the choice. Each realization is a
premise of the item table (P-realization), and a test pins that the runtime realizes it: the priority each
thread actually has, read back from the RTOS at the seal, and the threshold where one is used.

**What this changes elsewhere:**
- D8's "each worker thread is a fixed-priority, non-preemptive server" becomes "an R2 or R4 thread is …".
  R1 and R3 items are threads of their own.
- D7's slot costs are per R2 item. An R1 item costs a thread instead.
- RFC-0150's levels and RTIC (phase-562) correspond to realizations:
  - an RTIC task is R1 on hardware interrupt priorities;
  - its shared-resource ceiling is the Stack Resource Policy, which R3's threshold generalises.

**Mixing realizations on one core: the one analysis.**
- **What each realization is to the RTOS:**
  - an R1 or R3 item is a preemptible RTOS thread;
  - an R2 or R4 thread is also a preemptible thread, whose own items do not preempt each other.

  The fixed point (D9) is therefore a fixed-priority analysis with **limited preemption**: an item's response is
  - its own cost;
  - **blocking**: the longest item already running that it cannot preempt (a lower-order item in its R2 or R4
    thread, or a lower-priority thread inside its R3 non-preemptive group), plus lock blocking (D4);
  - **interference** from every higher-priority RTOS thread on the core, preemptively;
  - **interference** from higher-order items of its own R2 or R4 thread released before it starts.
- **The busy period spans several jobs.** A non-preemptive or threshold analysis that checks only the first
  job of a busy period is optimistic. That was shown for deferred preemption by Bril, Lukkien and Verhaegh
  ("Worst-case response time analysis of real-time tasks under fixed-priority scheduling with deferred
  preemption", Real-Time Systems 42, 2009), and the same correction applies to preemption thresholds (Regehr,
  RTSS 2002, UNVERIFIED citation). The analysis therefore iterates over every job in the level-i active
  period. The incubated `rta.rs` is checked against this before step 9 of the migration, and the D13
  simulator has a seed built for it.
- **R4's priority rule.** The thread's priority is the maximum of its running item's priority and those of
  its ready items, raised on release by whoever releases the item (the transport drive, a timer, an ISR's
  wake path). Without the raise, a high-priority item released while a low one runs would wait at the low
  priority behind middle-priority threads: Pathfinder's inversion inside one thread (D12). With it, the wait
  is ordinary non-preemptive blocking. Each raise is one priority-set call, charged per release.

**The mapping algorithm, with realizations** (replaces the grouping step of D16 point 2):
1. **Available realizations per target:**
   - R1, R2 and R4 on every RTOS;
   - R3 on ThreadX, and on Zephyr for its cooperative band;
   - on bare metal, the realizations of "Bare metal" below.
2. **Chain order and precedence** as D16 point 2 step 1.
3. **Start fully separated:** every item an R1 thread, placed on cores by worst-fit decreasing, priorities by
   RFC-0079. Check with the full analysis.
   - A deadline that fails here is **not** evidence that no realization can meet it. Fully preemptive
     scheduling does not dominate limited-preemptive scheduling: deferring preemption can shorten a response
     time, through fewer preemptions and their overheads (Buttazzo, Bertogna and Yao, IEEE TII 9(1), 2013).
     The search therefore continues with step 4's merges, which are tried even when resources allow R1.
   - A refusal says only "**no realization found by the search**", naming the item, the best bound reached and
     the term that sank it. It never claims infeasibility. A claim of infeasibility needs an exact or exhaustive
     test, and is reserved for the small images where exhaustive search over realizations is affordable.
4. **Compress to the board's resources:** while the stated RAM for stacks or the thread limit is exceeded, merge
   the pair of contexts on one core whose merge leaves the most slack. The merged context is:
   - an R3 group where the RTOS has thresholds and the two may not preempt each other anyway;
   - else R4 where their priorities differ;
   - else R2.

   Re-check after each merge.
5. **Termination and refusal:** each merge removes a context, so the loop ends. If no merge keeps every deadline
   while resources are still exceeded, the build refuses, naming the resource and the smallest shortfall.
6. Per-target pins (D8) restrict the search; they never widen it.

**What happens across modes (D16 point 3) under R1.**
- Creating a thread at a mode change would break P-closed after the seal. Every mode's R1 threads are
  therefore created at boot and wait on their wake primitive, and an item is released only in its own modes.
- Dormant threads still cost their stacks. The mapper may put items of **mutually exclusive** modes into one R2
  thread whose item set changes with the mode, which shares the stack. Such a merge is checked per mode.

**Bare metal** (no RTOS; phase-562's RTIC is the model). The primitives are the interrupt controller's
priorities and one main context:
- R1 is an item on its own interrupt priority, through a software-triggered interrupt (RTIC's dispatchers);
- R2 is the main loop, or one dispatcher shared by several items;
- R3 is the Stack Resource Policy's ceilings, which RTIC implements by masking (BASEPRI on Cortex-M).

The priority count is the controller's (D11). A deadline that needs more priorities than the controller has is
a refusal.

**Multiple cores.** Every context is placed on one core at build time (partitioned). The affinity primitives
are:
- Zephyr's `SCHED_CPU_MASK`;
- FreeRTOS's SMP core affinity;
- ThreadX SMP's thread exclusion;
- NuttX's `sched_setaffinity`.

Global scheduling and arbitrary affinity stay unanalysable and are refused, as RFC-0151 D12's note (section 11)
rules. A target whose RTOS cannot pin a thread to a core gets no multi-core mapping.

## Migration order

1. Land the in-flight steps: #6820 (the end-of-pass lock, event-driven ticks, named wake sources), #6832 (its
   drain is the first `transport` item and is being built now), #6714, #6833 and #6819.
2. **A cheaper callback-group table** (D7): names stored once and indexed, which saves about 170 bytes per
   slot. It is independent of everything else here.
3. **The simulator and the adversarial search (D13)**, against today's analysis first. It needs no runtime
   change, and every finding sharpens the steps after it.
4. **The item key and the item table, read-only** (D6): fix the key function first, then generate the table,
   check it against the runtime's actual dispatch, and report the gaps. Nothing changes at run time.
5. **The analysis counts items** (D5), replacing the special terms; C_turn stays.
6. **Ready bits and wake routing for non-callback items.** Each item gets a ready bit and is routed to its
   worker thread's wake. Rule, learned on the #6832 branch: **registering an item wakes the parked worker
   threads**, or they never learn it is theirs.
7. **The runtime dispatches system items as items**, one kind at a time:
   1. transport (in practice first, through #6832's drain), including letting a worker other than the boot
      level's drive a session;
   2. services;
   3. reactions (`judge` stays in its callback's hold);
   4. monitors;
   5. chores.

   Each step moves work out of the owned pass and is gated by a test that the item's hold is its own.
8. **Placement by rule** (D4), with overrides.
9. **Timing evidence (D14)**: coverage and conditions on `Measured` costs, then two costs per safety item,
   budget monitors with shedding, and weakly-hard contracts. Static and probabilistic tools are added per board
   as they are adopted.
10. **The limited-preemption analysis** (D17): the multi-job busy period, thresholds and R4's raise, checked
    against the simulator's seeds before any realization other than R2 ships.
11. **RTOS facilities per port** (D16 point 5): the configuration switches, the compile-time create hooks in
    the headers nano-ros owns, the boot-time audit (P-closed), the read-back of interrupt priorities where the
    architecture allows, and the equal-priority slicing setting.
12. **Realizations in the runtime** (D17), one at a time, each gated by a test that reads the realized
    priorities back from the RTOS at the seal:
    1. R1 (a thread per item);
    2. R4 (priority follows the item, with the raise on release);
    3. R3 (thresholds on ThreadX, cooperative priorities on Zephyr).
13. **The derived mapping with refusal** (D8, D17), printed per target. One worker thread per level (R2)
    stays the starting point until the derivation is trusted. Images that call `spin_some` stay R2 or R4
    (Q1).
14. **The vocabulary proposal to rlm** (D15), signed off jointly with play_launch. It can start any time after
    step 4 fixes the item key, and runs in parallel with everything above.

## Decision points

Experiments the decisions above depend on. Each is a work item on #6848 with its own acceptance, scheduled
against the migration order. Its outcome is recorded here, and it either confirms the decision or replaces it.

| DP | After step | Question | Experiment | Confirms if | Otherwise |
| --- | --- | --- | --- | --- | --- |
| **DP1** | 7.1 (transport as an item) | Per RMW, does caller-mode driving beat the RMW's own task? | On each reference board (mps2 FreeRTOS, AN536 FreeRTOS, a Zephyr native_sim and an mps2 image, ThreadX, NuttX), compare receive latency, CPU per frame and worst observed RX-buffer fill under a saturating link, both ways | caller mode is no worse on latency and buffer fill | the RMW's own task stays that RMW's default, placed as a `foreign` item |
| **DP2** | 5 (the analysis counts items) | Is the per-item dispatch overhead C_turn small enough that items do not cost more than the special terms they replace? | Measure C_turn per board from the run-time counters; recompute today's verdicts under items | bounds no worse than today's on the in-tree images | C_turn is charged per worker-thread wake instead of per item, as an approximation stated in the report |
| **DP3** | 12 (realizations) | Split the executor lock per context? | Measure the shared lock's hold time and its blocking term in safety-image bounds | the blocking term is below 5% of the tightest safety deadline | split the lock per context (a runtime change, its own step) |
| **DP4** | 9 (budget monitors) | Is a monitor fast enough for the FTTIs in the in-tree safety images affordable? | Measure monitor cost and detection latency per board at the periods those FTTIs need | monitor CPU share below 5% per core | Q7 falls back to (a) for those items, and the report says why |
| **DP5** | 9, with step 3's search | What margin makes `Measured` hold in practice? | For each reference item: measured maximum vs the adversarial search's maximum, over many seeds | the search never exceeds the measured cost times the default margin, starting at 1.2 | raise the margin per board class to the observed ratio, or require `Static` evidence on that class |
| **DP6** | 10 (limited preemption) | Does the incubated `rta.rs` already iterate the multi-job busy period? | The simulator's seed built for it (D17), against `rta.rs` | `rta.rs` matches the simulator | fix `rta.rs` before any non-R2 realization ships |
| **DP7** | 12 | Is R4's priority raise affordable per board? | Measure the priority-set call per RTOS | below the blocking it removes, on the reference images | the mapper never chooses R4 on that board |

## Questions and decisions

- **Q1. The owned pass.** (a) Remove it: every image runs items through levels. (b) Keep it as a single-level
  mode for C users of `spin_some`, but dispatch items one hold each inside it. Recommendation: (b), since it
  keeps the rclc-style API working. **Revisited after D17:** an image whose user code calls `spin_some` has
  one shared loop, so only R2 or R4 can realize it. The mapper keeps those items in R2 or R4 and refuses a
  guarantee that needs R1 or R3, naming the `spin_some` call. User code stays agnostic; the call is a fact
  the mapper respects, not a pin.
  **Ruled by the user, 2026-12-16:** `spin_some` keeps working. An image that calls it is realized by R2 or
  R4 only, and the mapper refuses any guarantee that would need R1 or R3 there, naming the call. (This is
  option (a) of the two the user was offered on #6848's thread; in this list's terms it is (b) plus the
  revisit above.)
Q2–Q4 and Q6–Q8 were **decided by the RFC owner under the user's delegation of 2026-12-16**: "prefer
practical engineering effort, and guarantees in practice; where a question needs experiments or further study,
fold it into the roadmap with a decision point". Each decision below holds until its decision point (DP, see
*Decision points*) says otherwise.

- **Q2. Transport reads. Decided: the mapper places them like any item (D17), within what the RMW lets
  nano-ros control.**
  - Where the RMW lets nano-ros drive the session (caller mode, #6832), the drive is an item. The mapper chooses
    its realization, with one extra constraint for guarantees in practice: the drive's R⁺ must keep the
    receive buffer from overflowing at the link's stated rate (D11 case 14). Otherwise the build refuses,
    naming the buffer and the rate.
  - Where the RMW owns its task (zenoh-pico's read and lease tasks on a multi-threaded platform), the task is a
    `foreign` item. The mapper sets only its priority, through the knobs that already exist
    (`zenoh_read_priority` and `zenoh_lease_priority`, RFC-0079's `priority_plan`), and its cost is measured.
  - There is no default "own task": under D17 that is R1, chosen only where a guarantee needs it.
  - **DP1** chooses each RMW's default mode.
- **Q3. Chores. Decided: one item per chore.** A slot without a group entry costs about 100 bytes (D7,
  measured), only two chores exist (D1), and one item each makes each chore measurable and placeable. No
  experiment is needed.
- **Q4. Missing release models on a safety image. Decided: denied, with derivation first.**
  - Before denying, the build derives what it can see:
    - a timer's period from the metadata probe;
    - a subscription's arrival from its producer's release over the data-flow edge (D3);
    - a service's from its clients' contracts.

    Each derived model is `Derived` evidence.
  - Only an item with no stated or derivable release model is denied on a safety image, naming the item and
    the fact to state. On other images it is a reported gap.
  - This keeps the engineering effort to the cases the build truly cannot see.
- **Q5. Who chooses the item → worker-thread mapping?** (a) The user only. (b) A tool only. (c) The tool derives it
  and the user may pin any part. Recommendation: (c), narrowed by the user's ruling of 2026-12-16 (D17): pins
  live only in the per-target deployment configuration, never in the contract, launch or user code, and a pin
  that breaks a guarantee is refused. The derived mapping is printed and every displaced choice reported.
  **Ruled by the user, 2026-12-16:** as recommended.
- **Q6. Mixed criticality in one context. Decided: never in a non-preemptive context unless the lower
  item's cost carries safety-grade evidence.**
  - In R2, R4 or an R3 group an item runs to completion, so a lower-criticality item that overruns blocks the
    safety item without limit, and no budget check can stop it mid-item. On a safety image, the mapper keeps a
    safety item out of such a context unless every other item in it has a cost with the evidence its
    requirement demands (Q8).
  - Separate preemptive contexts (R1, or threads at different priorities) are allowed. The remaining coupling
    is the shared executor lock (139's review): its blocking term stays in every bound until the lock is split.
  - Elsewhere, mixing is allowed.
  - **DP3** decides whether to split the executor lock per context.
- **Q7. Detection and reaction instead of a conservative cost. Decided: (b).** For an item whose requirement
  states a fault-tolerant time interval (FTTI), "detected within D and reacted within D + R" satisfies it.
  Only the monitor and the reaction need conservative costs. This is how ISO 26262 practice meets a
  requirement when static WCET tools are out of reach.
  - Where the requirement states a hard deadline and no FTTI, (a) applies: a conservative cost, with the bound
    holding under overrun.
  - The report names which kind of guarantee each item has.
  - **DP4** checks that a monitor fast enough for the FTTIs we see is affordable.
- **Q8. Evidence on a safety image. Decided: keep the `Measured` floor, made honest.**
  - A `Measured` cost records its coverage and conditions (D14 point 1), and carries a stated margin.
  - The adversarial search (D13) is pointed at each safety item's measured cost: it searches inputs and
    interference for a run above it. An exceedance the search finds is a refusal until the cost is
    re-measured with that case covered. This makes "measured" mean "measured, and attacked".
  - Probabilistic costs count only with the exceedance probability stated in the requirement. Static costs
    count wherever a board adopts a tool.
  - **DP5** sets the default margin from data, not by assumption.
- **Q9 (ruled by the user, 2026-12-16).** No realization is chosen by the user. The mapper derives it per
  target from the contract and the board's resources, and refuses where none can make the guarantee (D17).

## Changelog

- 2026-12-19: feedback loops, from the rlm design note `docs/design/feedback-loops.md` (rlm cdb5c7d,
  implemented in rlm v0.3.52):
  - D9's cycles bullet: a feedback loop is a chain with equal single-topic ends, routed once through a split
    of the topic's publisher, with the immediate-forward latency reading. "A feedback loop that crosses
    images stays refused" now reads "a release cycle"; a data-flow loop across images is bounded through
    RFC-0154 D7's cut, or Unanalysable naming the crossing's missing inter-arrival time;
  - D10 case 1: the cycle is a strongly connected component of the release relation, and only a stated rate
    makes it analysable (the iteration bound moved to the chain level);
  - D10 case 12: a data-flow cycle among co-released items is cut on a sampled edge, chosen by a walk from
    the loop chain's topic or, with none declared, from the lowest item key. No stated rank is asked for.
    The certificate records the cut.
- 2026-12-18: D3 and D15 item 2, read kinds and path reads, settled jointly with play_launch and taken in rlm
  v0.3.50:
  - a path states what it reads (`reads:`);
  - the read's wait comes from the reading path's release, through one rlm function;
  - `queue` adds to the reader's cost and loss, not to the hop;
  - an rclcpp storing callback is a triggering edge with its own load.

  The same release adds a chain's stimulus publisher as a chain element with the role `stimulus`. It is
  ranked as before, and charged nothing toward the chain's latency or feasibility.

  rlm v0.3.51 makes both derivations route a storing callback as a triggering hop, and only its cache's
  readers as sampled hops.
- 2026-12-16: correction to R4's analysis: a higher release in another elevated R4 thread is charged with
  that thread's longest lower item (inheritance-like term).
- 2026-12-16: correction to D17's mapping step 3: an R1 miss is not evidence of infeasibility, since full
  preemption does not dominate limited preemption. A refusal reports "no realization found by the search",
  never infeasibility.
- 2026-12-16: **Accepted by the user.** Implementation proceeds by the migration order, with the decision points
  DP1–DP7 recorded here as they resolve. The status moves to `Stable` once the mapping (step 13) ships and
  ARCHITECTURE.md is updated, per the drift rule.
- 2026-12-16: Q2–Q4 and Q6–Q8 decided under the user's delegation (practical effort, guarantees in
  practice), with seven decision points (DP1–DP7) placing the experiments they depend on in the migration
  order.
- 2026-12-16: migration order updated for D15–D17: the owned pass is kept (Q1), and new steps cover the
  limited-preemption analysis, the RTOS facilities per port, the realizations, the mapping with refusal, and
  the rlm proposal.
- 2026-12-16: the consistency pass after D17:
  - D17 gains the limited-preemption analysis for mixed realizations on one core (multi-job busy period,
    Bril et al. 2009), R4's priority-raise rule, the mapping algorithm with realizations (start separated,
    compress to the board's resources, refuse), modes under R1, bare metal (RTIC) and multi-core
    (partitioned only);
  - D5, D7, D13 and D16 point 2 are aligned.

  The user ruled Q5 (pins only in per-target deployment configuration) and Q1 (`spin_some` keeps working, and
  its images map to R2 or R4 only).
- 2026-12-16: D17, at the user's direction: execution contexts are what the RTOS provides. The fixed-attribute
  worker thread is no longer assumed. Four realizations (a thread per item; a shared run-to-completion thread;
  ThreadX preemption thresholds or Zephyr cooperative priorities; a shared thread whose priority follows the
  item), each built from verified RTOS primitives with its own analysis. Equal-priority time slicing is a
  stated target fact (FreeRTOS slices by default). The user ruled that contract, launch and user code stay
  RTOS-agnostic: the mapper derives the realization, and the build refuses where no realization can make a
  guarantee (Q9).
- 2026-12-16: D15, the repository split applied to items (rlm owns the vocabulary and the component items;
  each realizer owns its system items, mapping and hardware facts). D16, resolutions of the open questions,
  from the user's direction to study ROS sources and related work:
  - levels and worker threads reconciled;
  - a mapping algorithm grounded in PiCAS (RTAS 2021), with termination;
  - mode changes as a synchronous protocol with periodicity (Real and Crespo 2004);
  - sound best-case response times only (Redell and Sanfridson 2002);
  - an optional LET mode, as rclc implements it;
  - a survey of what FreeRTOS, Zephyr, NuttX and ThreadX provide for P-closed, interrupts, masked sections,
    budgets, lock handoff and cost counters, with the design consequences;
  - measurement paths for foreign facts;
  - the item-table format and the simulator's semantics.
- 2026-12-16: D10 case 12 cites L4's measurements on #6873 as the motivating evidence.
- 2026-12-16: D10 case 12, precedence from data-flow edges within a common release (L4's #6866): a producer
  runs before its co-released consumer with no hand-set rank, by dispatch order, derived priority or a
  release phase; premise P-precedence. Hardware cases renumbered 13-16.
- 2026-12-16: D14, timing evidence and practical guarantees, answering the user's question about WCET
  pessimism and paid tools: coverage and conditions on measured costs; two costs per item (mixed
  criticality, with shedding on overrun); detection-time guarantees; optional static analysis per board
  (OTAWA, Heptane, SWEET); probabilistic bounds as evidence; weakly-hard (m, k) contracts; observed
  percentiles beside bounds. Q7 and Q8 added.
- 2026-12-16: 133's chain review folded in:
  - D3 splits release edges from data-flow edges, with reads `triggering` or `sampled`, as the code's
    `InputKind` already does; there is no `callback → judge` edge, and the `completion → tick` hop gets a
    lemma;
  - D2 gains `max_gap`, refused as well as absent, `once`, aperiodic as sporadic with both facts absent, the
    tick/jitter coupling, `merge` policies, and J + R⁺ − R⁻;
  - D8 charges the hand-off overhead once;
  - D9 level 2: per-read lemmas, transport hops as items (the cut only at image or clock boundaries), polled
    drives as sampled hops, caller-mode drives as an expected gap until #6861, fault chains from the fault,
    cycle unrolling bounded, and the no-loss premise listed;
  - D4 rule 3 applies to triggering chains only.
- 2026-12-16: D12, eleven documented real-time failures (Mars Pathfinder, Apollo 11's 1202 alarms, Toyota's
  throttle control, the Patriot clock and the 787 counter, ROS 2 executor order, the revised CAN analysis,
  self-suspension analyses, scheduling anomalies, receive livelock, Spirit's memory growth, time jumps),
  each checked against this design, with the rules it adds. D13, adversarial verification: the adversary's
  power, four oracles, a simulator and the real runtime, a guided search with seeds, fitness, coverage,
  mutation and shrinking. Both at the user's direction.
- 2026-12-16: 139's runtime review folded in:
  - `judge` is a named term inside its callback's hold;
  - one transport `drive` item per session;
  - C_turn stays as dispatch overhead;
  - the chore list is cut to two triggered chores, with the supervision checks becoming monitors;
  - placing a drive high carries the whole link with it, and placement reports it;
  - an image without a table is unanalysed, not refused, and the item key `(owner, kind, name)` is fixed;
  - slots are a capacity of 256;
  - RTIC and bare-metal contexts are covered;
  - callback groups add a term across worker threads, and mutual waits across worker threads are refused;
  - migration gains the key, ready bits and wake routing steps.
- 2026-12-16: D11, the mapping from D0's software primitives onto hardware primitives (cores, the interrupt
  controller, timers, IRQs, IPIs and mailboxes, masking, spinlocks and hardware semaphores, FIFOs and rings,
  memory regions under an MPU, DMA and the bus, sleep states, the FPU), with four hardware edge cases
  (13-16), from the user's direction.
- 2026-12-16: D10, eleven edge cases worked as toy images, each with the rule it adds: causal cycles, fan-in,
  bursts (arrival curves), transport batching, budgets for drains placed high, P-nosuspend, pinned foreign
  contexts, unlisted locks, threads created after the seal, modes, cross-core edges. D2's `by` is a set.
- 2026-12-16: D0, primitive concepts and the closed world (premise P-closed), from the user's direction that
  every runnable job, drivers and transport included, is part of the whole-system analysis. Added the `driver`,
  `interrupt` and `foreign` item kinds; D9's resource checks cover heap and link bandwidth.
- 2026-12-16: 118's analysis review folded in: J + R inheritance and `count` (D2), drains as items, static
  rule 3 and monotone convergence (D4), the term table (D5), premises tested against the build (D6),
  intra-worker interference, dispatch order and P-order (D8), gaps naming what they sink (D9).
- 2026-12-16: D9, bounds at three levels (item, chain, whole system) from the one item table, from the user's
  third direction on #6848.
- 2026-12-16: D8, the item → worker-thread mapping, added from the user's second direction on #6848. Q5 and Q6 added.
- 2026-12-16: drafted from the user's direction on #6848 and the verified map on #6820.
