---
rfc: 0154
title: "End-to-end chain guarantees: a proved bound when the contract is enough, the missing fact named when it is not"
status: Draft
area: build-toolchain-codegen
since: 2026-12
last-reviewed: 2026-12-26
tracked-by: ["#6647"]
amends: [0150, 0151]
supersedes: []
superseded-by: null
---

# RFC-0154 — End-to-end chain guarantees

> Amended 2026-12-17 (nano-ros #6880): ros-launch-manifest v0.3.48 retired the subscriber's `max_age` and
> the loss count `drop`; their successors `max_latency`, `max_outage`, `availability` and a topic's
> `lossless` replace them where this RFC names them, and the data age at a subscriber is bounded by
> `max_latency + max_outage`.

**Status:** Draft (proposed 2026-12-14 at the user's direction; the questions at the end await rulings).
Tracking: #6647; its work items become sub-issues once the questions are ruled.

## Summary

When a contract states enough, the build gives a **mathematical guarantee** of a cause-effect chain's
end-to-end latency and data age, computed by algorithms whose correctness is **proved in Lean**, with the
Rust analyser tested against an executable model of them and, once the composition settles, each answer
checked by a certificate (D8). When the contract does not state
enough, the build says **which fact is missing, on which path, and which bound it would close**. It never
passes silently, and never assumes zero.

The work is built on RFC-0151's compiler: each analysis is a pass on the level whose facts it needs, every
missing fact is an `Absent` premise in the one diagnostic stream, and the runner-agnostic half lives in
ros-launch-manifest (rlm) while the RTOS half stays in nano-ros, as RFC-0151 D12 ruled.

The RFC settles six things RFC-0150 and RFC-0151 leave open or state only in outline:

1. **Merges** (D3). A node with two or more inputs is analysed from what its contract states about the
   merge (`sync:`, `sampled:`, `buffer:`), never from its code. Each input route is its own chain. A merge the
   author expects to run at one rate but whose contract cannot guarantee it is reported.
2. **Source kinds** (D4). Periodic, sporadic, event-triggered, aperiodic, fault-triggered and one-shot
   sources may mix in one chain. Each needs a stated set of facts, and the table of those facts is what the
   "missing" report quotes.
3. **Composition** (D5). Chains are cut at transport hops and clock domains, each segment is bounded by a
   published lemma, and one bound answers both reaction time and data age.
4. **Coupling** (D6). Two chains that share a callback, a level, a lock, a core, the transport or a link are
   coupled, and the build names what couples them. Real-time settings can be chosen per chain only where the
   chains are isolated: by disjoint resources, or by a reservation.
5. **Verification** (D8). The algorithms are proved correct in Lean, from rlm's written semantics and
   proofs. Differential testing against the executable Lean model, bounded checks and run-time premise
   monitors tie the proof to the shipped analyser; a per-build certificate is the layer that makes each
   answer provably sound, added once the composition settles.
6. **The boundary** (D10). rlm is the shared front and middle end and nano-ros and play_launch are its
   backends, as in rustc and its code generators; the interface between them is a versioned crate in rlm,
   two-way because the backends hand timing facts back.

## Motivation

### What exists

- **Per callback, analysed.** RFC-0150 S7 and `rta.rs` give each callback a response time under
  fixed-priority scheduling with preemption thresholds, with blocking, backend tasks, locks and interrupts,
  and a gap for each fact that is missing.
- **Per chain, specified but not built.** RFC-0150 S7.R6 hands each step's response time and hop delay to
  rlm to compose; S7.R7 says a chain missing either is unbounded and names the step. Neither is
  implemented. Arrival models along topics (S3) are not built either, so sporadic and event-triggered hops
  have no propagated model.
- **Measured at run time.** The executor's monitors check `max_outage`, `max_latency`, deadline misses and
  route latency on the target.
- **Proved in writing, in rlm.** rlm defines a contract semantics over timed traces
  ([contract-semantics.md](https://github.com/nano-ros-project/ros-launch-manifest/blob/fa4ae3a/docs/design/contract-semantics.md), section 4.3) and proves each composition rule it uses against it, in
  prose ([composition-proofs.md](https://github.com/nano-ros-project/ros-launch-manifest/blob/fa4ae3a/docs/design/composition-proofs.md)): series latency, the timer boundary (period plus jitter),
  fork-join with `sync:`, fan-in without it (conservative), rate propagation, drop along a route, and data
  age along a route with a sampled hop's longest producer gap (its theorems 1 to 6). Its `oracle` crate is
  a second implementation of the checker's rules in Datalog, run differentially. Its open question 1 asks
  whether to mechanise the proofs, and recommends written proofs first.
- **Proved mechanically: nothing about timing.** nano-ros's Verus proofs cover trigger and timer logic and
  time arithmetic. RFC-0150's evidence plan (section 5) puts only the construction lemmas into a Lean model;
  its timing lemmas cite the analyses they instantiate.

### What the user graphs contain

A survey of the in-repo graphs (2026-12-14):

| Shape | Where | Count |
| --- | --- | --- |
| One source, one sink, or a request round trip | most bringups | about 40 |
| Independent periodic chains in one image | `realtime-{rust,c,cpp}`, `levels`, `derived-sched-tasks-cpp` | 7 |
| A merge in code | `island-shaped`: a 30 ms timer reads the cached 10 Hz `alive` and republishes it in `diag` | 1 |
| A merge in a contract only | the `mode_ladder` fixture: `brake` has inputs fed from three 100 Hz timer paths and a 50 Hz one | 1 |
| Event and periodic inputs on one node | the `census_borrow` handler, `island-shaped`'s `/status`, the PX4 uORB demo | 3 |

No example uses `message_filters`, and no example contract states `sync:` or `arrival_curve`. The shapes the
user names (multi-rate merges, two sources at one rate expected to merge at that rate, event sources mixed
with periodic ones, independent chains on shared resources) are where real systems such as Autoware's
fusion nodes live, and where the repository has almost no coverage. D9 adds it.

### Why a proof, and why per build

A response-time bound is only as good as the argument that composes it. Published compositions have been
wrong before (the self-suspension review RFC-0150 cites found a large share of its analyses flawed), and the
composition here is new code. Proving the algorithms once, and testing the analyser against an executable
model of them, catches errors in both the argument and the code; checking each build's answer by
certificate later shrinks what has to be trusted to the Lean definitions and a small checker.

## Design

### D1 — Every chain gets one of three verdicts

| Verdict | Meaning | Carries |
| --- | --- | --- |
| `Bounded(b)` | every reaction and every data age along the chain is at most `b` | the premises it rests on, each with its kind (stated, measured, tool-bounded), and its certificate once D8's L-d is in place |
| `Unbounded` | no finite bound follows from what is stated | every missing fact, each as an `Absent` premise naming the path or endpoint, the field, and which segment it would bound |
| `Unanalysable` | a construct the analysis has no sound rule for (a plain mutex, an unanalysed multi-core cluster, an unbounded self-suspension) | the construct and the rule that refuses it |

`Bounded` against the chain's `max_latency` or its end's `max_latency + max_outage` (`max_age` until rlm v0.3.48) gives meets or misses. A bound that rests on a
premise of kind `Absent` is never `Bounded`; RFC-0151's lint levels decide whether `Unbounded` warns or
denies (deny on a safety image, as RFC-0151 Q8 ruled for the other real-time lints).

**The missing-fact report is the product, not an error path.** It lists, per chain, the smallest set of facts
that would make it `Bounded`, in the user's own vocabulary:

```
warning[RLM-chain-unbounded]: event chain `sensing_to_actuation` has no bound
  --> launch/system.contract.yaml:41:3
   = route 2 of 2: /radar/points -> fusion.fuse -> planner.plan -> /control/cmd
   = missing: `min_rate` on input `radar_points` of `fusion` (an event-triggered source needs its longest gap)
   = missing: `sync.max_interval` cannot guarantee a match: 20 ms < 60 ms needed for two 10 Hz inputs with 5 ms jitter each
   = route 1 of 2 is bounded: 84.0 ms
```

### D2 — The facts nano-ros hands up, per step

RFC-0150 S7.R6 names three per-step facts. Composition needs these, each with its premise kind:

| Fact | Per | Source in nano-ros |
| --- | --- | --- |
| `R⁺`, `R⁻` | callback | S7 response time; `R⁻` is 0 until a best-case analysis exists |
| activation | callback | S1's release kind: periodic `T` with jitter `J` (plus the kernel tick, D5), sporadic with **two** facts (`T_min` for interference, the longest gap for age; either absent or refused on its own), aperiodic (both facts absent, each named), served `(Q, P)`, event-triggered by topic or by a producer's completion, one-shot (start-up only) |
| read semantics | subscription | latest value (`sampled`, `buffer: latest`), or a FIFO of depth `d` with S3.R7's no-overwrite verdict |
| output event model | output endpoint | S3.R1: period, jitter `J + R⁺ − R⁻`, minimum distance |
| `δ⁺`, `δ⁻` | hop | the transport-delay pass (RFC-0150 section 6) |
| receiver sampling | hop | whether the receiver polls (a zenoh-pico or XRCE-DDS spin), and its period: a polled hop adds one sampling term |
| clock domain | stamp writer and reader | RFC-0150's `ε` per stamped crossing |

**Release edges and data-flow edges are two relations** (RFC-0155 D3). A chain is a path over **data flow**:
what reaches the output. An arrival model propagates over **release** edges: what makes a callback ready. A
triggering read (`InputKind::Triggering`) is both. A sampled read (`InputKind::Sampled { buffer }`) is data
flow only: the reader runs on its own timer, contributes M2's sampling term to the chain, and takes no load
from the producer. A merge's release is the contract's policy (`any` sums its inputs; `sync` follows D3's
table and M4/M5), never a plain sum where the contract says `sync:`. A release edge can also carry no data
at all, as a callback's `completion` releases its component's tick. That hop is event-triggered with `δ = 0`,
released at `J + R⁺ − R⁻` of the callback, and back to back under RFC-0155's P-order when the two share a
worker thread.

These are L4 facts (they depend on the board) flowing back to an L2 analysis (which does not), and S3 needs
`R⁺` while S7 needs S3's arrivals. D7 places that loop: one pass on the realized level, inside the image.

### D3 — Merges are analysed from the contract, per route

A merge's semantics come from its contract. nano-ros does not inspect the merging code, and does not need to:
the contract's vocabulary already says how the node combines its inputs.

| Contract on the merging path | Release rate | Output stamp | Each input route |
| --- | --- | --- | --- |
| `trigger: { input: [a, b] }`, no `sync:` | `f_a + f_b` (one release per message on each) | the triggering input's | a hop of its own; the other input interferes |
| a timer, with `a` and `b` `sampled` (`buffer: latest`) | the timer's | the timer's, carrying the latest of each | a **sampled hop**: the value waits at most one reader period plus its jitter, then the reader's response time |
| `sampled` with `buffer: queue` | the timer's | as above | a sampled hop whose backlog, not staleness, is the failure: S3.R7's check over one reader period |
| `sync: { policy: exact }` | at most `min(f_a, f_b)` | the matched set's | one segment per input up to the synchroniser |
| `sync: { policy: approximate, max_interval: W }` | at most `min(f_a, f_b)`; a lower bound only under rule M4 | the oldest of the set | as above |
| `sync: { policy: timeout_any, timeout: τ }` | bounded by the inputs and `τ` | the present inputs' | as above; a reaction includes `τ` |

**M1 — Each input route is its own chain.** An `event_chains` entry whose route passes a merge is analysed
once per input route that reaches it. rlm's proofs already bound each kind of route: its theorem 3 the
reaction through a fan-in (the maximum over branches, conservative without `sync:`), and its theorem 6 the
age along a route through a sampled hop, adding the producer's longest gap (`min_rate`). What is not settled
is which routes the derivation enumerates: `contract-theory.md` states that, without `sync:`, age "follows
only the triggering branch", which leaves out a sampled input whose value reaches the output (as
`island-shaped`'s `last_alive` reaches `diag`). Every such route is a chain, bounded by theorem 6. M1 therefore
needs one edit to rlm's documentation: the sentence in `contract-theory.md` ("Age depends on whether the
inputs are synchronised", around its line 274) is restated as "age along each input route", with the
triggering route as one of them. Q2 asks
whether `event_chains` should name the route it means, or the analysis should report every route.

**M2 — Sampled hop.** A value read as the latest by a timer of period `T_r`, release jitter `J_r` and
response time `R_r` reaches the reader's output within `T_r + J_r + R_r` of its publication (Davare et al.
2007; for consecutive hops on one processor, Dürr et al. 2019 tighten it). Needs: the reader's `rate` (and
`jitter` when nonzero), its `R⁺`, and `buffer: latest` or depth at least 1.

**M3 — Two sources at the same rate, no `sync:`.** The merging callback runs at `2f`, not `f`. When an
author writes the same rate on both sources, the build reports `RLM-merge-rate-sum` once: "path `fuse` is
released at 20 Hz (the sum of its inputs); to emit one output per pair, state `sync:`". It is a note on its
own and a warning when the path's own `rate` or a downstream contract says `f`.

**M4 — A matched set exists in every window only under a stated relation.** For two inputs of equal period
`T`, release jitters `J_a` and `J_b`, on one clock and with no stated phase (more inputs and the matched
release's own model follow the list):

- **`exact`** matches only identical stamps. Two independent timers produce identical stamps only if they
  share a stamp source, which no contract key states today. With no such fact the matched rate has no lower
  bound, and every route through the synchroniser is `Unbounded`, missing "a common stamp source for `a`
  and `b`".
- **`approximate`** can match whenever some stamp of `b` lies within `W` of a stamp of `a`. Any stamp of
  `a` has a stamp of `b` within `T/2`, so a set exists for every message when `W ≥ T/2 + J_a + J_b`, each
  `J` a timer's release jitter with the kernel tick in it (D5): two 10 Hz timers on a 1 ms tick need
  `W ≥ 50 + 1 + 1 = 52 ms`.
  Below that it holds only for a stated phase relation. That the synchroniser emits every set that exists
  is a property of its policy, recorded as a premise of `approximate` (message_filters' ApproximateTime),
  not proved here.
- **On two clocks**, with periods `T` and `T + ΔT` as measured, the phase drifts by `ΔT` per period, so a
  window below the bound misses for part of every `T²/|ΔT|`, and the matched rate has no lower bound. The
  missing fact is the clock relation (RFC-0150's `ε`), or a window at the bound.
- **Different rates** `T_a < T_b` give at most one set per `T_b`, and a set exists for every `b` message
  when `W ≥ T_a/2 + J_a + J_b`.
- **More than two inputs.** Take the slowest input `s` (period `T_s`, jitter `J_s`) as the reference. Every
  other input `i` has a stamp within `h_i = T_i/2 + J_i + J_s` of each message of `s`, and two of them may
  sit on opposite sides of it, so a set exists for every message of `s` when `W ≥ h_i` for every `i` and
  `W ≥ h_i + h_j` for every pair. With two inputs this is the rule above. It is conservative: the pair sum
  counts `J_s` twice, and for equal periods n stamps on a circle of length `T` always fit in an arc of
  `(n−1)T/n`, which bounds the spread of *some* set per period, though not of one holding every message of
  `s`. That tighter form is an open refinement, not a requirement.
- **What the bound is monotone in.** The required `W` never falls when a jitter grows, and never falls when
  a period grows and `s` stays the slowest input. It can fall when a period change makes a different
  input the slowest, because every `h_i` is measured from `s` and carries `J_s`. With `(T, J)` of
  `(100, 50)`, `(99, 0)` and `(10, 0)` µs, `s` is the first input and the bound is 155 µs. Raise the
  second period to 101 and it becomes `s`, with `J_s = 0`, and the bound is 105 µs. Both numbers are
  sound for their own inputs; the drop is the pair sum's double count of `J_s` going away. Taking the
  minimum over choices of `s` is not sound: the set per message, and the release period `T_s`, hold only
  for the slowest input. A proof of monotonicity states the fixed reference. The evidence is in
  `nros-rt-ir`'s `merge` module: the Kani proofs `the_bound_is_monotone_in_every_jitter` and
  `the_bound_is_monotone_in_a_period_that_keeps_the_reference`, the Kani cover
  `the_bound_can_fall_when_a_period_moves_the_reference` (which must stay satisfied), and the unit test
  `a_period_that_moves_the_reference_can_lower_the_window_bound`, which pins the example above.
- **Stamps, then arrivals.** `W` and the bound above are over **message stamps** (`header.stamp`), so the
  `J_i` in them are stamp jitters: the release jitter of whatever set the stamp, a sensor's capture or a
  timer's release. The synchroniser's callback is released on **arrivals**. Input `i`'s message arrives
  `L_i ∈ [L_i⁻, L_i⁺]` after its stamp, where `L_i` is that input segment's own bound (upstream response
  times and transport, D5).
- **The matched release.** When the bound holds, the callback is released once per message of `s`, so its
  period is `T_s`. A set holds `s`'s message, and every other member's stamp lies within `W` of it, so the
  last member arrives at most `J_s + W + max_i L_i⁺` after `s`'s nominal release, and the set cannot be
  released before `s`'s own arrival at `L_s⁻`.
- **Emission.** When the policy emits a complete set is a separate fact, `D_emit`: the time from the arrival
  that completes the set to the callback's release. message_filters' ApproximateTime can hold a complete set
  until later messages rule out a better candidate. A policy that emits on completion states
  `D_emit = 0`; one that states nothing leaves it `Absent`, and the route `Unbounded`, missing "the
  synchroniser's emission delay".
- **Together**, the matched release is periodic in `T_s` with jitter
  `J_s + W + (max_i L_i⁺ − L_s⁻) + D_emit`, measured on arrivals. The stamp-level part, `J_s + W`, is
  what C1's `release_model` computes from the stamps. The arrival spread and `D_emit` are added where the
  input segments' bounds are known: in the fixed point (D7), whose iterates move `L_i`.

**M4 and rlm's `sync-feasibility` rule.** rlm v0.3.43 ships a check (`sync-feasibility`) that requires
`max_interval` (or `timeout`) to be at least the **slowest** input's period, on the reasoning that otherwise
"the synchronizer can never find a match window wide enough". For `exact` and `approximate` that reasoning
does not hold: with equal periods and no jitter, every message of one input has a message of the other within
`T/2`, so `W = 0.6 T` always has a set, and the rule refuses a window M4 shows is enough. The rule's condition
is sufficient (it implies M4's whenever the jitters are below about a quarter of the slowest period) but not
necessary, and it ignores jitter, so with large jitters it can also accept a window that is not enough. The two
answer different questions only for `timeout_any`: there the rule asks whether the slowest input can contribute
before the timeout expires, which M5 does not, and it stays. **Proposed: M4 replaces the rule for `exact` and
`approximate`** (for `exact`, the window is not the question: a common stamp source is), and the rule keeps
`timeout_any`. That is an rlm change both realizers consume, so it needs play_launch's agreement under RFC-0151
D12; Q7 asks for the ruling. Until then, C1 leaves the rule in place and reports M4 beside it.

**M5 — `timeout_any`.** An output follows the first input of a set within `τ` plus the response time, so a
reaction bound exists through any input. The age of an input that did not arrive is not bounded by that
output; the route through it is reported as "may be absent from the output".

**M6 — Interference.** Whatever the merge, every input releases or wakes the merging callback, so its load on
other callbacks is charged at the sum of its inputs' arrival curves (RFC-0150 §7.2), even where only one
route is on the chain.

### D4 — Source kinds, and the facts each needs

Sources of different kinds may meet in one chain or one node (the `census_borrow` handler has a timer, a
service-triggered path and an external event input). The analysis needs, per source:

| Source | For its load on others (interference) | For reaction time and data age | Missing fact when absent |
| --- | --- | --- | --- |
| periodic (`timer`) | `rate` | `rate`, `jitter` | none beyond `jitter` (0 when unstated, as rlm reads it) |
| sporadic or event-triggered from outside (`input` from no publisher in the image), its keys read on the **receiving subscription** (the resolver refuses `min_rate` and `max_rate` on `topics.<name>`) | `arrival_curve.min_interarrival` or `max_rate` | `min_rate` (its **longest** gap: a sampled reader of a source that may fall silent has no age bound) | `min_rate` for age; `max_rate` for interference |
| `aperiodic` | as above | as above | both, named |
| fault-triggered (a `max_outage` or `min_rate` fault's reaction) | the detection's rate | the detection time: the monitor's period plus its response time | the monitor's period |
| a service or action request | the client's rate, through the request topic | the client's rate and the server's `R⁺` | the client's rate |
| `once` | none | out of the steady-state analysis (RFC-0150 S7.R11 covers start-up) | none |

An event source and a periodic source on one node are no special case: each route is its own chain (M1),
each source's load is charged by M6, and each route needs its own source's row.

### D5 — Composition

For each chain route:

1. **Derive the route** from the contract's `trigger:` and `output:` facts through the topic graph (rlm
   already derives event-chain routes).
2. **Cut it** at every transport hop and every change of clock domain. Günzel et al. (ACM TECS 22(4), 2023)
   prove that the reaction-time and data-age bounds of a chain are at most the sum of its segments' bounds,
   and that each cut costs at most one maximum inter-arrival time plus one worst-case response time of the
   crossing, with no assumption about clock synchronisation. A stamp compared across a crossing adds `ε`
   (RFC-0150 S7.R6).
3. **Bound each segment** with the lemma that matches its hops:
   - a sampled hop: M2 (Davare et al. 2007; Dürr et al. 2019);
   - an event-triggered hop into a FIFO with S3.R7's no-overwrite verdict: `δ⁺ + R⁺` of the reader;
   - a hop with a logical execution time: the period plus the LET (Hamann et al. 2017), independent of `R`;
   - a synchroniser: the input segment's bound, plus M4's wait for the set (`W` past the route's own
     message, then the other members' arrival spread and `D_emit`, as M4's matched release states) or M5's
     `τ`, plus the fusing callback's `R⁺`.
4. **One bound for both metrics.** Günzel et al. (ECRTS 2023) prove that the maximum reaction time and the
   maximum data age of a cause-effect chain are equal under almost any scheduler, so the bound answers both
   `max_latency` and `max_outage`. The rule's premises are recorded with the verdict, and a chain outside them
   is analysed for each metric apart.
5. **Emit the certificate** (D8).

Every step that lacks a fact contributes its `Absent` premise to the verdict instead of a number, so one run
reports every missing fact of every route at once.

**A timer's release term includes the kernel tick, a stated overhead.** A timer falls due between ticks and
is made ready at the next one, so every release term built from a timer (a source's longest gap, M2's `J_r`,
an arrival derived from a timer's publisher) is `(T, J + tick)`, the jitter S7 charges the same timer
(#6786). An unstated tick is a missing fact, never 0. A timer's `jitter` is 0 when unstated (D4) only because
its lateness is that tick: the default and the tick term stand or fall together. A sporadic record's period
is `T_min` and gives no `(T, J)`.

**Known over-approximation: the tick counted twice downstream.** `R⁺` is measured from the nominal release,
so it already holds the tick lateness, and an output's jitter `J_release + (R⁺ − R⁻)` counts the tick twice.
That is sound, and it stays until `R⁻` exists; then it is removed at both sites together, `nros-rt-passes`'
`fixed_point::behind` and the guard hop's `j + r` in `guard_hops`. It is never removed by dropping the tick
from the release.

**Realised on items** (RFC-0155 D9, level 2). Once every runnable job is an item, a chain's path holds
system items too, and four rules keep the composition above sound and free of double counting:
- **The transport hop is items, not a cut, inside an image.** The segment across a hop is `R⁺` of the
  sending item, plus `δ⁺`, plus `R⁺` of the receive interrupt where stated, plus `R⁺` of the session's
  `drive` item, whose interference already holds the whole link. Step 2's cut, with its one inter-arrival
  plus one response time per crossing, stays only where one side has no item: a hop that leaves the image,
  or a change of clock domain (which adds `ε`).
- **A co-released sampled hop under precedence costs the producer's `R⁺`, not M2's extra period.** When the
  sampling reader and the producer are released together with the same period on one executor, and the
  runtime dispatches the producer first with its message merged before the reader runs (RFC-0155's
  P-precedence, from L4's #6866), the reader always sees the message of its own release. The hop then adds
  the producer's `R⁺`, not one reader period plus jitter. Without that premise stated and pinned by a test,
  M2 stands: #6866 measured a timer-only pass reading a 10 ms-old message at 100 Hz.
- **A polled drive makes the hop a sampled hop.** Where the drive is released by its poll timer, not by the
  frame (D2's "receiver sampling"), the receiving side is bounded by M2, not as an event-triggered hop. On a
  caller-mode board the drive's `R⁺` needs the board's stated drain cost (#6861). Until it is stated, every
  chain through a received message there is `Absent`, naming that key.
- **A thread hand-off is charged once.** The kernel's per-job overhead (`o_rel + o_sched + o_cs`) sits in the
  `R⁺` of the item a cross-thread wake releases. The edge itself adds only the inherited jitter. A co-located
  consumer pays no context switch, and has none in its `R⁺`.
- **A fault-triggered chain starts at the fault.** Its source term is the detection time from D4's
  fault-triggered row (the monitor's period plus its `R⁺`), not the monitor item's release. Starting at the
  release is one monitor period short.

Step 4's premise that no message is lost or overwritten is listed with every item-level bound, beside
RFC-0155's P-order. Without that premise, reaction time and data age are reported apart.

### D6 — Coupling between chains, and when settings can be chosen per chain

**Coupling is a relation the build computes.** Chains `A` and `B` in one image are coupled through:

| Shared | Effect on the other chain | Level |
| --- | --- | --- |
| a callback (RFC-0150 §7.1) | runs at the more urgent chain's rank | L3 |
| a level's worker | one started, less urgent callback blocks (preemption thresholds) | L3 |
| a resource of RFC-0151 D13 (the executor lock, an RMW session mutex, a driver) | blocking by the resource's protocol | L3 |
| a core or a scheduler cluster | interference from every more urgent callback | L3 |
| the transport tasks of one RMW session | they run above every tier, so a burst on one chain delays all (issue 0506) | L4 |
| a network link | the link carries every flow of the session (RFC-0150 section 6) | L4 |
| a queue | backlog and loss | L2 |

An L3 pass, `chain-coupling`, reports the coupling graph: its connected parts are the groups of chains that
are actually independent, and each edge names its cause. A chain coupled to another is still analysed soundly
(the other chain's work is interference or blocking in its response times); the report is what lets an
author see why one chain's change moved another's bound.

**Choosing settings per chain.** Fixed priority on one core is one total order, so priorities on a shared
core are allocated globally (RFC-0079's chain-aware ranking already is). Settings can be chosen per chain
only where chains are isolated:

- **by disjoint resources**: different cores or clusters, no shared lock, and no shared transport session
  (which, with one session per image today, means different images); or
- **by a reservation**: each chain, or each group of coupled chains, runs inside a served release (budget
  `Q` per period `P`, RFC-0150 S7.R2b). The reservation is checked once against the core; inside it, the
  chain is analysed against its own supply alone (compositional scheduling with a periodic resource model,
  Shin and Lee 2003), so its settings can change without re-analysing the others.

The transport cannot be isolated by a reservation on the callbacks. It stays a coupling unless the traffic
that reaches it is bounded per chain: by the senders' stated rates, or by run-time rate enforcement
(arrival-curve monitors, Neukirchner et al. 2012). Q4 asks which default applies when an image states
neither.

### D7 — Feedback loops: one is needed, and it stays inside one image

The data flow has one loop that soundness requires, and three that it does not.

**Arrivals and response times (needed).** In an event-triggered chain, a callback's releases are its
upstream callback's outputs, whose jitter is `J + R⁺ − R⁻` of that callback, and its own `R⁺` depends on the
interference of every callback ahead of it, whose releases depend on theirs. So S3 needs S7's response times
and S7 needs S3's arrivals: holistic analysis (Tindell and Clark 1994). A single round would either use jitters
that are too small, which is unsound, or worst cases nobody can state. Where every hop is time-triggered
(timers reading the latest value, or a logical execution time), releases depend on no response time, the
arrivals are known before the analysis starts, and one round suffices: the loop exists only for
event-triggered hops.

The loop runs **inside one image, as one pass on RFC-0151's realized level** (RFC-0151, "Fixed points are
passes too"), not between rlm and the realizer. rlm's arithmetic (S3's rules and `sched::rta`, RFC-0151 D12)
is a library the pass links, beside the realizer's own platform terms. The pass's body is the iteration:

1. Start every output jitter at its publisher's release jitter.
2. Run the response-time analysis with the image's platform terms.
3. Propagate arrivals with the new `R⁺` and `R⁻`.
4. Repeat until nothing changes, or until a response time passes its deadline or a jitter passes a stated
   horizon; then the affected callbacks miss and nothing downstream is `Bounded`.

Every term is monotone non-decreasing in the jitters, so the iteration reaches the least fixed point or the
bound. The iteration moves jitters only, never periods, so M4's reference cannot change during it, and the
bound's dependence on which input is slowest does not affect convergence. The pass is pure: it iterates
internally and its result records each round, so each round's facts can be emitted (RFC-0151 D7), and
the pass manager stays acyclic.
The exchange between rlm and a realizer is then one request and one reply: the Timing IR down, the final
step facts (D2) up, with the fixed-point values among them.

**Across images (not needed).** The cutting theorem (D5 step 2) bounds each crossing between images by one
maximum inter-arrival time plus one worst-case response time of the crossing, so separate images need no
joint fixed point. The exception is a medium several images share, such as a CAN bus, where each image's
traffic jitter loads the others: that link gets a bandwidth reservation per image, which breaks the loop, or
one system-level iteration of the same monotone kind, run by whichever driver composes the system.

**Allocation and analysis (not needed: an optimisation).** Priorities, levels and reservations chosen at L3
change the response times, and a chain that misses could be fixed by allocating differently. Any allocation,
analysed once, gives sound verdicts, so this loop is a search, not a soundness requirement. Allocation stays
deterministic and once (RFC-0079's chain-aware ranking), with S7.R10's sensitivity reporting the headroom; a
bounded search (such as Audsley's optimal priority assignment, with chains as constraints) may be added
later, outside the analysis, analysing each candidate with the same passes.

**The running system and the model (between builds only).** The monitors detect a premise that is false on
the target (G9), and traces measure real execution times and delays. A measurement updates the versioned
per-board timing profile, with premise kind "measured", and a rebuild re-verifies everything. A person
approves the profile change. The running image never rewrites its own model: that would make the guarantee
depend on the behaviour it bounds.

### D8 — Verification: the algorithms proved in Lean, and layers that carry the proof to each answer

The user's aim is that **the algorithms are proved correct in Lean**. That proof is the base of the plan. On
its own it says nothing about the analyser that ships, which is Rust code: a proved algorithm with a buggy
implementation still gives wrong answers. The layers above the base close that gap at different costs; each
is a choice, listed with what it guarantees.

**Base — the algorithms, proved in Lean.**

- the semantics: rlm's contract semantics (timed traces, `pub`, `recv`, a path's bound, a hop's transport
  bound; contract-semantics.md section 4.3), extended with jobs and job chains so reaction time and data age
  are stated as in Günzel et al.'s tutorial (ACM TECS 24(1), 2024), which defines both over one model;
- rlm's written theorems 1 to 6, mechanised (this answers rlm's open question 1, written or mechanised);
- the soundness of each algorithm the build runs: fixed-priority response-time analysis with preemption
  thresholds (S7.R1, after Prosa's abstract response-time analysis, Bozhko and Brandenburg, ECRTS 2020,
  which is in Coq and has to be redone), arrival propagation and its fixed point (S3, D7), the merge rules
  (D3), and chain composition with the cutting and equivalence theorems (D5);
- that a set of values the equations cannot raise bounds the real behaviour (Knaster and Tarski: the least
  fixed point of a monotone operator is its least such point), which lets the iteration be checked without
  repeating it;
- the definitions written so they also **execute**, so the Lean model doubles as a test oracle (below).

No Lean library covers schedulability, network calculus, holistic analysis or cause-effect chains today; the
surveys found mechanisations of response-time analysis and network calculus in Coq and Isabelle only, and of
holistic propagation and chain composition nowhere. The development builds its own definitions, taken from
rlm's written semantics so the two cannot drift. Q1 asks where it lives.

**Layers that tie the proof to the shipped answers:**

| Layer | What it adds | Cost | Recommended |
| --- | --- | --- | --- |
| L-a Differential testing | the Rust analyser and the executable Lean model run on generated contracts and must agree; also against rlm's Datalog oracle and an independent analyser (MAST implements holistic analysis); `cargo-mutants` measures whether the oracles catch injected bugs | low; the pattern AWS used for Cedar, whose Lean proofs found 4 bugs and differential testing 21 more (Disselkoen et al., FSE 2024) | yes, first |
| L-b Bounded checks | Kani harnesses (already set up in this repository) and property tests on the arithmetic: monotonicity, no overflow, totality | low | yes |
| L-c Model-checking cross-check | small examples modelled exactly as timed automata in UPPAAL, so an over-approximation that is not a bound shows up | medium, small examples only | for the worked examples |
| L-d Per-build certificate | rlm emits each bounded chain's route, cuts, lemma per segment, numbers and fixed-point values; a checker proved in Lean accepts it or the build fails. Every shipped answer is then sound whatever the analyser's bugs (the POET approach: Maida, Bozhko and Brandenburg, ECRTS 2022; CertiCAN did the same for an industrial CAN tool, RTAS 2019) | medium: a certificate format and a small checker, run from Lean or as a Verus-verified Rust twin | yes once composition settles; Q6 |
| L-e Verified implementation | translate the Rust analyser into Lean (Aeneas, Ho and Protzenko, ICFP 2022) and prove it equal to the algorithm | high while the code still changes | deferred |
| L-f Run-time premise checks | monitors on the target for what every proof assumes: arrival curves (Neukirchner et al., RTSS 2012), `min_rate`, `max_latency`, `max_outage`, execution budgets; Copilot and its Ogma front end generate RTOS monitors and already target ROS 2 | low to medium; the executor already has the latency, outage, rate and deadline monitors | yes: G9 |

The base plus L-a, L-b and L-f is the plan the user's aim needs. L-d is what makes each build's answer
provably sound rather than tested, and is recommended once the composition stops moving. L-e is deferred.

**Inside the compiler: validators and specification items.** The layers above sit on the verification
RFC-0151 already gives every pass, and the new passes use it the same way:

- **Validators (RFC-0151 D2).** The Timing IR gains invariants the `routes`, `merge-semantics` and
  `chain-compose` passes rely on, checked after the lowering that produces them, always in tests and debug
  builds: every route is a sequence of paths joined by topics and ends at an output its `event_chains` entry
  names; every merge path has a release rate by D3's table; every route's segments cover it with no gap and no
  overlap; no verdict is `Bounded` while one of its premises is `Absent` (G3 as an invariant, not only a
  test). A failed validation is an internal compiler error, never a user diagnostic.
- **Specification items (RFC-0151 D17).** Each rule here is an item with an id, its statement, the code it
  can raise and a validation test: a minimal contract for which it must fire and one for which it must not.
  The items are D3's M1 to M6, each row of D4's table, each step of D5, D6's coupling causes and the
  reservation rule, and D7's fixed point. The traceability table (rule, code, test, RFC section) is generated,
  and an item with no test is a gate failure. D9's fixtures are those validation tests.
- **Proof references.** Each specification item names the Lean theorem that proves it (or says that none does
  yet), so the generated table reads rule, code, test, theorem. A rule whose theorem is missing is reported in
  the table, never hidden; the table is what tells a reviewer which verdicts rest on a proved rule and which on
  a tested one.
- **The executable model in the test suite.** L-a's differential test runs the executable Lean definitions
  over every validation test's contract, beside the Rust passes, so each specification item is checked against
  the proved definition as well as against its expected diagnostic.

**What is assumed, and said so.** Per-callback execution times and per-hop transport bounds are premises with
their evidence kind (RFC-0150 A1, A2), never proved; L-f is what catches one that is false on the target.

**The contract theory to formalise rlm in.** rlm's contracts read naturally as assume-guarantee contracts
(Benveniste et al., "Contracts for System Design", 2018): a node assumes its inputs' rates and arrivals and
guarantees its outputs' bounds, and refinement and composition are the theory's own operations. The
assumptions and guarantees about timing are best written as arrival curves, as in real-time interfaces
(Thiele, Wandeler and Stoimenov, EMSOFT 2006), which is also the form S3 already uses. Timed interface
automata (de Alfaro, Henzinger and Stoelinga) are more expressive than rlm needs. The surveys found no
published work that combines assume-guarantee contracts with ROS 2 timing: rlm fills that gap.

**Vocabulary.** rlm keeps its own semantics as the normative one and publishes a mapping to the automotive
timing standards, so users coming from them can read a contract: `max_latency` to AUTOSAR TIMEX's latency
constraint (reaction), `max_latency + max_outage` to its age constraint, `sync:` to its synchronisation constraint, triggers to
its event-triggering constraint, with EAST-ADL TADL2 alongside. CCSL (MARTE's clock constraint language) is a
useful reference semantics for the `sync:` policies only.

### D8a — Per-build certificates: what is checked today, and what a failure does

Amendment 2026-12-26, the user's approval to emit certificates and run ros-contract's Lean checker in nano-ros builds. It scopes D8's L-d to what ros-contract's checker covers at v0.3.70. It is a proposal for review; nothing is implemented yet.

#### Purpose

Every nano-ros build that runs the response-time analysis also writes a certificate for the bounds it claims. It then runs ros-contract's Lean checker (`rta-check`) on that certificate, and records the checker's answer next to each bound. The analysis stays the producer; the Lean checker decides which bounds are Certified. This shrinks what has to be trusted for a Certified bound to the Lean definitions, the checker, and the facts the certificate cites.

#### What can be certified today

| Claim | Checker | Best verdict today |
|---|---|---|
| A callback's response time on one core, in a priority band where it and every more urgent task have proved releases (today: timer tasks with a stated period and jitter) | `rta-check` format 5 at ros-contract v0.3.70: one `answerAll` case per core, every task claimed, `r_ends: "callback"` | Certified |
| The same, in or below a band holding a message-released task | `rta-check` answers `unanalysable releases` (see Releases) | Analysed |
| A callback behind a budget server (`budgeted`), one that suspends, one under nested or other unjudged locks or an unstated queue, a level with a backlog (a burster not done before its next message), or a multi-core carry-in (the format is one core) | `rta-check` answers `unanalysable` | Analysed |
| End-to-end chain reaction time and data age (RFC-0154 D5) | none: the general certificate checker (ros-contract #30, proof plan M3) is open | Analysed |
| Hazard and supervision bounds built on chains | none, as above | Analysed |

Within one core the checker covers rank order and equal ranks, release jitter (from the nominal or the actual release), a task that waits one more pass (judged by pass count), per-task tails with the executor's tail lock (per piece or whole tail), plain locks taken on one level and ceiling locks (`ceilingIn`), and burst levels. So a Certified verdict covers per-core response times only. It never covers a chain until ros-contract #30 lands, and the report says so on every chain row.

The encoder writes one case per core with a claim for every task (`check: "answerAll"`) and `r_ends: "callback"`, the event nano-ros reports deadlines at. A per-claim `answer` case cannot be used: it answers `burst` on any level whose callbacks may take several messages per dispatch, and every nano-ros subscription may.

#### Verdicts

Each analysed bound carries one of three verdicts:

- **Certified:** `rta-check` answered `bounded` for the claim. The guarantee is conditional on the case's premises holding, and the report shows them beside the verdict (see Premises).
- **Analysed:** the analysis bounds it, but no checker vouches for it: an out-of-scope claim (the table above), or an `unanalysable` answer (the report names the checker's `Why`).
- **Unbounded:** the analysis gives no bound. The missing facts are named as today (RFC-0150 L7.3); no certificate is written for it.

Checker outcomes map as follows:

| `rta-check` output | Meaning | Verdict |
|---|---|---|
| `"bounded"` | the claim is proved from the case's facts | Certified |
| `"not_shown"` | the checker refuses the analysis's claim | certificate failure: the claim is reported as refused, never silently downgraded to Analysed (see Failure behaviour) |
| `{"unanalysable": "<Why>"}` | outside what is proved | Analysed, naming the Why |
| an `{"id","error"}` line, or exit 1 | our encoder wrote a case the checker cannot decode | tool error: the build fails under every profile |

The Rust port of the checker (`nros_orchestration_ir::rta_check`) stays differential evidence, run in nano-ros's own tests against Lean's answers. It never makes a verdict Certified: only the Lean binary's answer does.

#### Where the certificate is written

The analysis runs in one place on every road: the nros CLI's real-time passes (`nros-rt-passes`), which build the analysis input from the image's model and its image facts. The certificate is written there too, beside the analysis outputs in the image's build tree, as `<build>/nros/certificate/<image>.jsonl` (`rta-check` input, one case per core) and `<image>.answers.jsonl` (the checker's output). Each road reaches the passes as it does today:

- cargo road: `nros build` / `nros configure`;
- cmake road: the configure step, which runs the CLI;
- west road: the Zephyr module's configure hook, which runs the same CLI.

The encoder is new work. Today's report-only proved check (`rta::proved`) builds a small core per claim from the terms its fixed point charged; the certificate states each real core once, every task claimed. The per-claim check stays as differential evidence. No road gets a second encoder. The certificate is a build artifact: never committed, and stale exactly when the analysis input is, so it is regenerated whenever the analysis reruns.

The check itself runs on the build host or in CI, never on the target.

#### Format stability

The certificate pins `rta-check` format 5 at ros-contract v0.3.70. From v0.3.70 on, a released format number never changes meaning, new facts get a new number, and older numbers stay decodable unless a ros-contract CHANGELOG entry refuses them. Moving nano-ros to a newer format is a normal pin bump (`RLM_REVISION`, the differential's cases and answers). No chain certificate format exists yet, and none is stable in any version.

#### Releases

Format 5 reads an absent `releases` as `proved`, so leaving the field out would assert that every task keeps its period and jitter. For a message-released callback that is false: nothing proves the publisher's rate. The encoder therefore states `releases` on every task:

- `"proved"` only on a timer task whose period and jitter are stated (or carry a bound source);
- `"unproved"` on every message-released task.

A claim is then Certified only where its level and every more urgent level hold no unproved task: today, timer-only priority bands. Every other claim answers `unanalysable releases` and is Analysed.

**Ruling (user, 2026-12-26).** A subscription's release rate that is stated and monitored at run time, but not proved, goes to the checker as `"unproved"`: those claims stay refused (`unanalysable releases`). The same claims are also reported in a second, separately labelled result, checked with the stated rate as the release: **"assuming the monitored publisher rate"**. User-facing output uses exactly that wording. The labelled result is never Certified and never counts toward a guaranteed bound. It says what the bound would be if the run-time monitor's rate holds, which the monitor detects when it does not. The report-only proved check (`rta::proved`) takes the same shape when it moves to format 5.

#### Provisioning the checker

- **Toolchain:** Lean `leanprover/lean4:v4.37.1` via elan (`proofs/lean-toolchain`); no lake packages, no mathlib. The binary is built from the tag with `cd proofs && lake build rta-check` and lands at `.lake/build/bin/rta-check`.
- **Size:** about 3.3 GB of toolchain on disk; the binary is about 137 MB, with the Lean runtime statically linked and dynamic glibc only.
- **Proposed:** ros-contract attaches a prebuilt `rta-check` for x86_64 and aarch64 Linux to each tag. `nros setup` fetches the one the pin names as an SDK store entry with a sha256 in `nros-sdk-index.toml`, the same way as every other pinned tool. Building from source with elan stays the fallback, at the same pin. (Publishing those assets is an outward action in ros-contract and needs the user's approval there; until then only the source fallback exists.)
- `nros doctor` reports whether the pinned checker is present and matches its sha256. A build whose profile needs Certified refuses to start without it, naming `nros setup`, rather than reporting every bound Analysed.

#### Premises

A Certified answer holds only if the case's facts hold. The certificate records the source of every fact it cites, and the report lists them per bound:

| Fact | Stated by |
|---|---|
| Tasks, levels, ranks, thresholds, periods, jitter, locks and their protocol | the contract and the derived placement (stated) |
| Kernel overheads, pass chores, monitor-check cost | the board's timing profile (stated by the platform file, from a measurement) |
| Execution times | the contract, or a measurement |
| Tail costs, sections | the analysis's derivation from stated facts |

Certified is the checker's verdict and is not capped by premise kind; nearly every cost nano-ros has is measured. Instead:

- the certificate lists every premise with its source (contract, platform file, measured, or bound), per ros-contract's `host-facts.md`;
- a report may call a bound **guaranteed** only when it is Certified and every premise it rests on has a requirement, derived or analysed source (a high-water mark seen in runs is evidence, not such a source);
- on a safety image, every bound that a hazard's FTTI check or a `fault_reaction` consumes needs a guaranteed bound (with the interim rule below while chain bounds cannot be Certified); the image's other bounds may be Certified with their measured premises shown. A default image accepts Certified with measured premises, and shows those premises next to the verdict.

**Ruling (user, 2026-12-26): the interim rule for safety images.** Until ros-contract can certify chain bounds (ros-contract #30), a safety image enforces "guaranteed" only for the per-core bounds an FTTI check or a `fault_reaction` consumes directly. A chain-consumed bound is reported as "analysed, not certified", with the reason (no checker for chains yet), and does not fail the build. When #30 lands and nano-ros pins a ros-contract version with the chain certificate checker, chain-consumed bounds come under the full rule: they too must be guaranteed, or the safety image's build fails.

#### Failure behaviour

| Outcome | Default image | Safety image (a contract path carries `supervise:`) | Integrity-level profile (RFC-0150 7.3, proposed) |
|---|---|---|---|
| Certified | reported | reported | reported |
| Certified, resting on a measured premise | reported, measured premises shown | build fails where an FTTI check or a `fault_reaction` consumes the bound directly (per-core); a chain-consumed bound is reported "analysed, not certified" until ros-contract #30 | as the profile states per level |
| Analysed (out of scope or `unanalysable`) | reported as Analysed, with the reason | reported; fails the build where an FTTI check or a `fault_reaction` consumes the bound directly (per-core); a chain-consumed bound is reported "analysed, not certified" until ros-contract #30 | as the profile states per level |
| `not_shown` (the checker refuses a claim) | warning naming the claim and the case; the bound is reported as refused | build fails | build fails |
| Checker absent | every bound Analysed, with a note naming `nros setup` | build fails, naming `nros setup` | build fails |
| Tool error (exit 1, undecodable case) | build fails | build fails | build fails |

The default image only warns on `not_shown` because today's analysis is not yet certified everywhere, and a warning there is the signal to file a fix: when the checker shows the analysis is wrong, the fix goes in with a test.

#### Not in scope

- Chain, hazard and supervision certificates, until ros-contract #30.
- Running the checker on a target.
- Any new contract key.

#### Open questions

1. Do the prebuilt checker assets live in ros-contract releases (the user's decision in 241's session), or in nano-ros's SDK distribution?
2. Should the default image fail on `not_shown` once the encoder covers every core, so that any refusal is a build failure everywhere?

### D9 — Examples that exercise each rule

One workspace example with real merges, built and run like the others:

| Node | Shape | Rules it exercises |
| --- | --- | --- |
| `fusion.pair` | two 10 Hz sources on a stated 1 ms tick, `sync: approximate` with `max_interval` at M4's bound (52 ms), and a variant below it | M3, M4 |
| `fusion.sample` | a 20 Hz timer sampling a 50 Hz and a 5 Hz source | M1, M2 |
| `fusion.event` | an external event source with `min_rate` and `max_rate`, and the same node without `min_rate` | D4, the missing-fact report |
| two unrelated chains on one core, then inside reservations | coupling reported, then isolated | D6 |

Each diagnostic code gets a contract-only fixture beside the RTF fixtures in `nros-orchestration-ir`, so a
rule is tested before the example builds.

### D10 — The interface between rlm and its realizers

The pipeline has the shape of rustc and its code generators: a shared front and middle end, and one backend
per target behind a common interface (rustc's `rustc_codegen_ssa`, implemented by the LLVM, Cranelift and
GCC backends). Here rlm is the front and middle end (L0 to L2 and the passes on them), and nano-ros and
play_launch are the backends (each its own L3 and L4). RFC-0151 D12 ruled that split; this section makes
the boundary a versioned interface, because chain composition needs it in both directions.

| Direction | Content |
| --- | --- |
| down: rlm to a realizer | the Timing IR (L2) and the verdicts of the shared passes |
| up: a realizer to rlm | D2's step facts for the hops it realizes, each with its premise kind, in the shared term list of D12 |
| shared | the diagnostic type and origins, the premise vocabulary, the certificate format |

Two things differ from a compiler's code generators and decide where the composition runs:

- **The facts flow back.** A code generator returns code. A realizer returns timing facts that the shared
  analysis needs (D7), so the interface is two-way.
- **One chain can cross backends.** A chain from an RTOS image to a Linux host has steps realized by
  nano-ros and by play_launch, so it can be composed only above both, in rlm, much as link-time
  optimisation sees object files from more than one compiler.

**Inputs** (L0), and which side reads each:

| Input | Read by | Feeds |
| --- | --- | --- |
| launch files (XML, Python, YAML) | play_launch's resolver | L1, the SystemModel |
| contracts (`*.contract.yaml`, `system.contract.yaml`): triggers, rates, `sync:`, `sampled:`, `buffer:`, latency, age, event chains, QoS | rlm | L1 and L2 |
| `system.toml`: images, boards, tiers, knobs | nano-ros | L1 (image configuration) to L3 |
| `package.xml` and interface files (`.msg`, `.srv`, `.action`, `.idl`) | nano-ros codegen | types and sizes |
| board descriptors | nano-ros | L3 and L4 |
| RMW descriptor (`nros-rmw.toml`, its `[realtime]` part) | nano-ros | L4: transport tasks, locks, delays |
| per-board timing profile and WCET profile | nano-ros | L4: execution times and overheads |
| play_launch's platform file (`realization:`, `overrides:`, host model) | play_launch | its L3 and L4 |
| lint configuration (safety image or not) | each driver | every level |

**Outputs**, by producer:

| Output | Producer |
| --- | --- |
| SystemModel and Timing IR, each emittable | rlm |
| chain verdicts, missing-fact diagnostics (`RLM-`), certificates and the Lean checker's verdict on each | rlm |
| shared views (chain waterfall, AMALTHEA export) | rlm, incubated in nano-ros |
| generated entry code, sched task tables, priorities, executor and pool sizes, the sizing descriptor, rendered cargo configuration and Kconfig | nano-ros |
| monitor rows (age, rate, latency, deadline), `nros-plan.json`, `NROS-` diagnostics, Perfetto timelines | nano-ros |
| step facts for the hops it realizes, back to rlm | nano-ros and play_launch |
| process and container plan, `SCHED_FIFO` priorities, affinity, cgroups, run-time rule interception, `PL-` diagnostics | play_launch |

The interface lives in rlm as one crate, versioned with its tag, holding the L2 types, the step-fact and
target-term types and the certificate format. A new target is then a new backend: its L3 and L4 lowerings,
its target record and its step-fact export. Everything at L2 and above is reused unchanged. The driver stays
per realizer, as D12 ruled, until a third backend gives a reason to share it.

### D11 — Where each piece runs

| Level | Pass | Owner | Codes |
| --- | --- | --- | --- |
| L2 Timing IR | `merge-semantics`: M3 to M6 | rlm | `RLM-merge-*` |
| L2 | `routes`: one chain per input route (M1) | rlm | |
| L2 | `arrivals`: S3's rules, run inside L4's fixed-point pass (D7) | rlm, as a library | |
| L2 | `chain-compose`: D5 and the certificate | rlm | `RLM-chain-*` |
| L3 Dispatch IR | `chain-coupling` and `reservations` (D6) | nano-ros | `NROS-chain-coupled` |
| L4 Realized IR | `rta`, transport delay, `ε` (D2's facts) | nano-ros | existing |
| outside the build | the Lean development and checker | Q1 | |

The response-time arithmetic and the composition are incubated in nano-ros and move to rlm `sched::rta`
once settled, as RFC-0151 D12 ruled; the same holds for these passes.

## What the design promises

Each promise holds on the running image under RFC-0150's assumptions (A1: every execution time used bounds
the real one; A2: every external input honours its stated keys and every transport bound used is true; A3:
every kernel construct behaves as its capability row says; P-group, P-lock, P-inventory), and each verdict
names the premises it rests on, with their kind.

| | Promise | Rule it comes from | Checked by |
| --- | --- | --- | --- |
| G1 | A callback with verdict Meets(R) completes every job within R ≤ D of its release | RFC-0150 S7.R1 to S7.R5, L7.1 | `rta`, proved in Lean (D8 base), tested against the executable model (L-a) |
| G2 | A chain route with verdict Bounded(b) has every reaction time and every data age at most b | D5, rlm theorems 1 to 6, the cutting and equivalence theorems | the proved composition (D8 base), differential testing (L-a), and the certificate checker once L-d lands |
| G3 | No verdict is Bounded or Meets while it rests on an absent fact; every chain reaches exactly one verdict, and an Unbounded one lists every missing fact, with path, field and the segment it would bound | D1, RFC-0150 L7.3 and its totality rule | the pass's totality tests; with L-d, the certificate format cannot carry an `Absent` premise |
| G4 | A `sync:` merge has a lower bound on its output rate only where M4 shows a matched set always exists; otherwise the rate is reported unguaranteed | D3 M4 | `merge-semantics` |
| G5 | A subscription that passes S3.R7 never overwrites an unread sample | RFC-0150 S3.R7, L3.3 | `arrivals` with `rta` |
| G6 | A requirement of at most m misses in K jobs that is met holds over every window of K | RFC-0150 S7.R8-wh | `rta` |
| G7 | Every coupling between two chains is reported with its cause; a chain inside a reservation keeps its verdict whatever another chain inside its own reservation does | D6 | `chain-coupling`, `reservations` |
| G8 | Verdicts hold from the start-up horizon, and after a mode change from its horizon | RFC-0150 S7.R11, S7.R12 | `horizons` |
| G9 | A requirement in mode Monitored has each violation detected within its detection time, which is how a premise that turns out false on the target is caught | RFC-0150 S8, L8.2 | the executor's monitors (`max_outage`, `max_latency`, rate, latency, deadline) |

**Not promised, and reported as such:**

- a bound through an RMW or link with no timing profile: zenoh-pico and XRCE-DDS have no published delay
  analysis, so their hops carry an `Absent` transport premise until nano-ros profiles them;
- a multi-core cluster with no sound analysis for its policy (RFC-0151 D14), or a lock with no protocol
  (D13): Unanalysable;
- best-case response times (R⁻ is 0 until an analysis exists), so jitter bounds are conservative;
- the truth of a stated or measured execution time: A1 is a premise, displayed with its evidence kind, never
  proved.

## Relationship to other RFCs

- **RFC-0150.** Fills in S7.R6 and S7.R7 (the chain rules), §7.2 (merges, now per route), and the evidence
  plan's timing half (section 5): the timing algorithms are now proved in Lean, not only cited.
- **RFC-0151.** Places these passes per D11; states the arrivals/response-times loop as its one fixed-point pass on RIR (D7), and makes D12's
  boundary a versioned interface (D10).
- **RFC-0153.** Its declared premises and their containment are the vocabulary D1's premises use.
- **RFC-0079.** Priority allocation stays global per core; D6 adds reservations as the way to isolate.
- **RFC-0155.** Its item graph is where these chains run. The two edge relations (its D3, mirrored in this
  RFC's D2) and this RFC's D5 "realised on items" rules come from the chain review of #6855, so the two RFCs
  have one edge vocabulary.

## Questions for the ruling

- **Q1 — Where the Lean development lives.** (a) A directory in rlm, beside the semantics and the written
  proofs it mechanises. (b) Its own repository, pinned by rlm. Recommended: (a). The definitions, the
  composition (and later the certificate format) change together, and rlm's conformance suite already runs the cases
  each realizer pins.
- **Q2 — Which route an `event_chains` entry means at a merge.** (a) Every input route, each reported
  (M1). (b) The author names the route (a `via:` key, proposed to rlm). Recommended: (a) by default, with (b)
  as an option, because the triggering-input-only rule rlm uses today under-reports a sampled input whose
  value reaches the output.
- **Q3 — `RLM-merge-rate-sum`'s level.** (a) A note, a warning only when a contract downstream says the
  single rate. (b) Always a warning. Recommended: (a); the sum is correct ROS behaviour, and only the
  mismatch is an error of intent.
- **Q4 — The default when coupled chains state no reservation and no rate bound reaches the transport.**
  (a) Analyse them coupled and report the coupling (sound, no isolation). (b) Require reservations on a safety
  image. Recommended: (a) everywhere, plus (b) on a safety image through RFC-0151's lint levels.
- **Q5 — Same-rate sources with no stated phase.** (a) Assume no relation and apply M4. (b) Add a contract
  key for a common stamp source or a phase (a proposal to rlm). Recommended: (a) now, (b) proposed, because
  only a stated relation can make `exact` analysable.

- **Q6 — The per-build certificate (D8, L-d).** (a) Prove the algorithms in Lean and test the Rust against
  the executable model (base, L-a, L-b, L-f), and add the certificate checker once the composition settles.
  (b) The certificate from the start. (c) No certificate. Recommended: (a). It matches the aim of proving
  the algorithms, the testing layers catch most implementation bugs at low cost, and the certificate is what
  then turns a tested answer into a proved one.

- **Q7 — rlm's `sync-feasibility` rule (D3, after M4).** (a) M4 replaces the rule for `exact` and
  `approximate`, and the rule keeps `timeout_any`: an rlm change, agreed with play_launch. (b) Keep both,
  the rule as a stricter lint beside M4's guarantee. Recommended: (a). The rule refuses windows that always
  match and ignores jitter, so it is neither the guarantee nor a safe approximation of it; one rule, with its
  proof, is what both realizers should read.

## Design rationale

- **Contract, not code, for merges.** The merging code is the user's and may be any ROS pattern; reading it
  would need a front end per language and still miss intent. The contract already has the vocabulary
  (`sync:`, `sampled:`, `buffer:`), and an analysis that reads only the contract gives the same answer on
  every runner, which is what rlm's place requires.
- **Per route, not per node.** A node's output may carry data from every input. Analysing only the
  triggering input is the natural shortcut and is unsound for age whenever a sampled value is republished.
- **Prove the algorithm, test the implementation, certify the answer later.** Proving the Rust analyser
  itself correct (Aeneas) would mean verifying code that is still changing. Proving the algorithms and
  testing the code against an executable model of them catches most bugs at low cost (Cedar's experience);
  checking each answer against the proved theorem by certificate then moves the remaining trust to a small
  checker and lets the analyser change freely (the POET approach).
- **Reservations for independence.** The alternative, assigning priorities per chain and hoping they do not
  interfere, is unsound on a shared core. A reservation is the standard construct that makes one chain's
  analysis independent of another's, and the executor already enforces one (RFC-0150 S7.R2b).

## References

- Davare et al. "Period Optimization for Hard Real-time Distributed Automotive Systems." DAC 2007. doi:10.1145/1278480.1278553
- Dürr, von der Brüggen, Chen, Chen. "End-to-End Timing Analysis of Sporadic Cause-Effect Chains in Distributed Systems." ACM TECS 18(5s), 2019. doi:10.1145/3358181
- Hamann, Dasari, Kramer, Pressler, Wurst. "Communication Centric Design in Complex Automotive Embedded Systems." ECRTS 2017.
- Günzel et al. "Timing Analysis of Asynchronized Distributed Cause-Effect Chains." RTAS 2021.
- Günzel et al. "Compositional Timing Analysis of Asynchronized Distributed Cause-Effect Chains." ACM TECS 22(4), 2023. doi:10.1145/3587036
- Günzel, Teper, Chen, von der Brüggen, Chen. "On the Equivalence of Maximum Reaction Time and Maximum Data Age for Cause-Effect Chains." ECRTS 2023. doi:10.4230/LIPIcs.ECRTS.2023.10
- Günzel, Teper, von der Brüggen, Chen. "End-to-End Latency of Cause-Effect Chains: A Tutorial." ACM TECS 24(1), 2024. doi:10.1145/3703630
- Tindell and Clark. "Holistic Schedulability Analysis for Distributed Hard Real-Time Systems." Microprocessing and Microprogramming 40, 1994.
- Shin and Lee. "Periodic Resource Model for Compositional Real-Time Guarantees." RTSS 2003.
- Neukirchner et al. "Monitoring Arbitrary Activation Patterns in Real-Time Systems." RTSS 2012.
- Bozhko and Brandenburg. "Abstract Response-Time Analysis: A Formal Foundation for the Busy-Window Principle." ECRTS 2020. doi:10.4230/LIPIcs.ECRTS.2020.22
- Maida, Bozhko, Brandenburg. "Foundational Response-Time Analysis as Explainable Evidence of Timeliness." ECRTS 2022. doi:10.4230/LIPIcs.ECRTS.2022.19
