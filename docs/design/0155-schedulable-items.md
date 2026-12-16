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
placed onto levels and threads **from those properties and from the chains through them**, not from where the
code happens to run today. The analysis counts every item the same way. One generated item table feeds both the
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

Items are placed onto levels and threads by rules over their properties.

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
7. Remove the owned pass's catch-all, per Q1.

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

## Changelog

- 2026-12-16: drafted from the user's direction on #6848 and the verified map on #6820.
