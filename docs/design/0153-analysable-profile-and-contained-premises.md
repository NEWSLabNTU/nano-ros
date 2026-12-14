---
rfc: 0153
title: "Safe and unsafe real time: an analysable profile, and premises contained by enforcement"
status: Draft
area: build-toolchain-codegen
since: 2026-12
last-reviewed: 2026-12-13
tracked-by: ["#6480"]
amends: [0151]
supersedes: []
superseded-by: null
---

# RFC-0153 — Safe and unsafe real time

**Status:** Draft. The direction was approved by the user on 2026-12-12; the questions at the end are open.

## Summary

Rust splits a program into a safe subset, which the compiler checks, and `unsafe` blocks, where the
programmer states what the compiler cannot check, and contains it behind a safe interface. This RFC gives a
multi-core real-time image the same shape, inside RFC-0151's compiler:

1. **The analysable profile is the safe subset.** An image inside it gets its timing bounds by construction:
   every callback is bound to a cluster whose scheduling policy has a sound analysis, every arrival is bounded
   by the contract, every shared resource uses a named protocol, no callback blocks, allocates or loops without
   a bound, data crosses cores only through bounded buffers or logical execution time, and the executor is one
   whose analysis is sound.
2. **`unsafe` is a declared premise.** Where the analysis cannot derive a cost, rate or bound, the author states
   it, with a reason and an evidence level, like an `unsafe` block with its `// SAFETY:` comment.
3. **A premise is contained.** The component that rests on it runs under an enforced budget, so a wrong premise
   can only make that component miss, never the components around it. A premise without containment is what a
   safety image refuses, which is the user's ruling of 2026-12-13 on `rt-premise` and `rt-realization`, given a
   way out.
4. **Shared hardware is a premise every multi-core image carries** until the board isolates it: caches, the
   bus and DRAM. The board states it in its timing profile, backed by isolation, by a structured execution
   model, or by measurement under stress.

The facts come from the launch file (placement), the contract (rates, deadlines, QoS, the endpoint inventory),
the ROS API calls the code makes (callbacks, groups, timers, via the census), the board's timing profile, and,
new here, rustc and LLVM as front ends for facts only the code holds: blocking calls inside callbacks, loop
bounds, stack depth and execution-time inputs.

## Motivation / problem

RFC-0150 derives bounds and RFC-0151 organises the derivation as a compiler, but neither says which images are
analysable by construction and which are analysable only because the author said so. Today the difference is
visible only as findings: `rt-premise` when a bound rests on an unstated fact, `rt-realization` when the board
cannot build what the analysis assumed. On 2026-12-13 the user ruled that a safety image refuses both. That is
the right default, and it leaves an author with nowhere to go when a fact genuinely cannot be derived: a vendor
driver's execution time, the arrival rate of an external bus, the interference of a shared cache.

Rust has the same problem with memory safety, and its answer is well understood. Most code is checked; the rest
is marked, justified and encapsulated, so an error in it cannot escape its boundary through the safe interface
(Jung et al., RustBelt, POPL 2018). Real-time systems have a matching answer, assembled from known pieces:

- **a restricted, analysable subset:** Ada's Ravenscar profile (Burns, Dobbing and Romanski, Ada-Europe 1998),
  extended to partitioned multiprocessors in Ada 2012, and RTIC's stack-resource-policy tasks in Rust (Kruglyak
  and Lindgren, SIES 2013, after Baker 1991);
- **temporal isolation:** a reservation that a component cannot overrun, such as the constant bandwidth server
  (Abeni and Buttazzo, RTSS 1998) or the periodic resource model (Shin and Lee, RTSS 2003), so that what happens
  inside it cannot change anyone else's bound.

Multi-core adds one premise no single-core design has: tasks on different cores still share caches, the
interconnect and memory, and that interference is part of every execution time unless the board removes it.

## Design

### D1 — The analysable profile is the safe subset

The profile is RFC-0151 D15's `nros::analysable` lint group, widened for multi-core. An image inside it needs no
premise beyond the facts the build derives or the contract states. Its restrictions, each with the premise it
protects and the code that reports a breach:

| Restriction | Protects | Breach reported as |
| --- | --- | --- |
| Every callback is bound to one cluster, and the cluster's policy has an implemented, sound analysis: a one-core cluster (fixed priority with preemption thresholds, RFC-0150), or a global cluster once its analysis exists (for global fixed priority, Bertogna and Cirinei, RTSS 2007) | the per-cluster analysis applies (RFC-0151 D14) | `rt-realization` (unanalysable cluster) |
| Every input's arrivals are bounded by the contract: a rate, an arrival curve, a budget, or an action's release keys | sporadic or periodic tasks (RFC-0150 S1) | `rt-unbounded-release` |
| Every shared resource names one of D13's protocols: `SameLevel` or `Ceiling` within a core, `MrsP` across cores (Burns and Wellings, ECRTS 2013); `None` is outside the profile | bounded blocking | `rt-premise` (a resource with no protocol) |
| No callback blocks, allocates without a bound, or loops without a bound, unless the wait is a declared suspension (D2) | no hidden self-suspension; a finite execution time | new: `rt-unbounded-code` (D5) |
| Data crosses cores only through a bounded buffer or under logical execution time | no cross-core lock outside the protocols; bounded data age | `rt-premise` (an undeclared cross-core channel) |
| The executor's dispatch is the one the analysis models, and its multi-threaded path is free of the published starvation (Teper et al., "Thread Carefully", IEEE TCAD 43(11), 2024; checked by #6472) | the dispatch model | `rt-realization` |
| No entity is created after start | a finite, declared task set (the endpoint inventory, RFC-0150 S1.R11 to S1.R17) | the inventory's own refusals |

Logical execution time is the cross-core channel of choice because it makes data age exact and independent of
response-time variation: a step reads at its release and publishes at release plus its interval (Giotto,
Henzinger, Horowitz and Kirsch, Proc. IEEE 2003; data age per Becker et al., JSA 2017). The executor already
provides the semantics (`ExecutorSemantics::LogicalExecutionTime`, RFC-0150 Option B).

### D2 — `unsafe` is a declared premise

A premise is a fact the analysis uses and cannot derive. It is declared where the fact belongs, in the same
shape everywhere:

```yaml
# in a contract
premises:
  /lidar_driver/on_frame:
    exec: 1.8ms                  # the fact
    because: "vendor driver, no source; measured on the target board"
    evidence: measured           # the RFC-0150 §6.7 scale
    contained_by: budget          # D3
```

Board facts (a kernel's per-release overhead, an interrupt's rate) go in the board's timing profile, and an
RMW's in its `nros-rmw.toml`, with the same three fields: the value, `because`, and `evidence`. The evidence
scale is the one transport claims use (RFC-0150 §6.7, being unified with execution times in #6457): declared,
derived, tested, measured, probabilistic, static.

A declared premise is not a gap. A gap (`rt-premise` today) is a fact nobody stated; a declared premise is a
fact someone stated and justified. The analysis uses it, and every verdict that rests on it carries it, by name
and evidence level, the way RFC-0150 P3 tags a weakened verdict.

### D3 — A premise is contained

Rust's `unsafe` is sound to use because an unsafe block is encapsulated: its error cannot leak through the safe
interface. The real-time counterpart is temporal isolation. A component that rests on a premise runs under an
enforced budget: at most Q of execution every P (the industrial form is AUTOSAR OS timing protection, a per-task
execution budget whose overrun the OS detects and confines), enforced by the kernel (NuttX `SCHED_SPORADIC`, a ThreadX time
slice) or by the executor (`SchedClass::Sporadic`, which charges each dispatch and carries an overrun as debt,
#6149). Its interference on everyone else is then bounded by the budget, not by the premise: at most
⌈t/P⌉·Q, plus one carried-in job for the executor's server (RFC-0150 S7.R2b). If the premise is wrong, the
component overruns its own budget and misses its own deadlines; every other bound still holds.

So:

| Premise | Contained | On a safety image |
| --- | --- | --- |
| declared, and its component runs under an enforced budget | yes | accepted; the component's own verdict carries the premise, the others carry nothing |
| declared, not under a budget | no | refused, `rt-premise`, naming the budget to add |
| not declared (a gap) | no | refused, `rt-premise`, naming the fact to state (as #6471 does) |

This is why the user's ruling is compatible with real systems: a safety image with a vendor driver is not
refused for having one, only for letting the driver's premise reach everyone else.

Containment also has a premise: that the budget is enforced. The realization check (`rt-realization`) already
reports a budget the board cannot enforce, so an uncontained premise cannot pass as a contained one.

### D4 — Shared-hardware interference is a board premise

On a multi-core board, a task's execution time depends on what the other cores do to the caches, the
interconnect and DRAM. A per-core analysis that uses execution times measured alone is unsound there. Every
multi-core image therefore carries one premise per board: the interference bound. The board's timing profile
(RFC-0151 Q5's ruling) states it, backed by one of:

- **isolation:** cache partitioning and memory-bandwidth regulation, so each core's share is enforced (MemGuard,
  Yun et al., RTAS 2013), which is containment (D3) applied to hardware;
- **a structured execution model:** memory phases and compute phases scheduled apart (PREM, Pellizzoni et al.,
  RTAS 2011), so interference is bounded by construction;
- **measurement under stress:** execution times measured with the other cores running worst-case memory load,
  or a multicore response-time analysis over each task's resource demands (Altmeyer, Davis et al., RTNS 2015).

A board that states none carries the gap, and a multi-core safety image is refused until it does
(`rt-premise`, `dim = "core-interference"`, #6307). A one-core board carries no such premise. This is the
interference that EASA AMC 20-193 asks a multi-core certification to account for.

### D5 — rustc and LLVM as front ends for code facts

Some facts only the code holds. Two existing compilers read it already:

- **rustc**, through a driver that runs a lint pass (`rustc_driver` with a `LateLintPass`, as Clippy and Dylint
  do, with no compiler plugin): it walks each callback's body, and every function it reaches, for blocking calls
  (`std::thread::sleep`, a mutex `lock`, a synchronous service call, a channel `recv`), allocation and unbounded
  loops. It reads the HIR or MIR, so it sees the code after macro expansion, where a callback is a concrete
  function.
- **LLVM**, on the image's bitcode: the call graph (what a callback can reach, including through C), loop trip
  counts from scalar evolution where they are constant, and per-function stack sizes (rustc's
  `-Z emit-stack-sizes`, the input to call-graph stack analysis such as `cargo-call-stack`). These are the inputs
  a static WCET tool (aiT, OTAWA) needs, and a measured stack floor (#2400) can be checked against.

Their findings enter RFC-0151's levels like any other pass: a blocking call is an L3 fact about a callback (a
suspension point), a loop bound and a stack depth are L4 facts about the realization. They report through the
one driver, under new lints:

| Lint | Default | Safety image | Finding |
| --- | --- | --- | --- |
| `rt-unbounded-code` | warn | deny | a callback reaches a blocking call, an unbounded allocation or a loop with no bound, and no premise declares it |
| `rt-uncontained-premise` | warn | deny | a declared premise whose component has no enforced budget (D3) |

C and C++ callbacks get the LLVM half (clang emits the same bitcode); the rustc half is Rust-only. A component
whose code neither front end can read (a binary library) has no code facts, so its execution time and blocking
are premises (D2), contained (D3).

### D6 — Where each piece lives in RFC-0151

| Piece | RFC-0151 level | Pass or input | Exists today | New here |
| --- | --- | --- | --- | --- |
| the analysable profile | all, as a lint group | D15 `nros::analysable` | the group's design; the coded findings and lint levels (#6471); the safety deny set | the multi-core restrictions of D1 |
| cluster binding and policy | L3 | D14 clusters | clusters designed; one-core clusters analysed | the rule that only an analysed policy is inside the profile |
| bounded arrivals | L2 | S1 release rules | rates, arrival curves, budgets; action keys proposed (rlm #13) | none |
| named protocols | L3 | D13 resources | the five protocols modelled (Q7) | `MrsP` as the profile's only cross-core lock |
| declared premises | L2 to L4 | the contract, board profile, RMW descriptor | gaps reported as `rt-premise`; the evidence scale (RFC-0150 §6.7, #6457) | the `premises:` declaration, `because` and `evidence` on every fact |
| containment | L3 and L4 | the budget pass and S7.R2/S7.R2b | executor and kernel servers, debt carry (#6149), the S7.R2b bound | the rule that a declared premise needs a budget, and `rt-uncontained-premise` |
| shared-hardware interference | L4 | the board timing profile (Q5) | the per-board profile ruled; #6307 open | the interference premise and its three backings |
| code facts | L3 and L4 | rustc and LLVM front ends | contract-level `call:` checks (`blocking_calls`); measured stack floors | the rustc lint pass and the LLVM passes, `rt-unbounded-code` |
| analysable executor | L3 | the dispatch model | the starvation regression test (#6472) | none |
| entity inventory | L1 and L2 | S1.R11 to S1.R17 | the inventory and its run-time check | none |

So most of the safe subset exists in pieces. What is new is (a) the profile drawn as one boundary, (b) premises
as declared, evidenced and contained facts rather than as gaps, (c) the hardware-interference premise, and (d)
the code front ends.

## Alternatives considered

- **Refuse every premise on a safety image (today's ruling, unrelieved).** Sound, and unusable: no image with a
  vendor driver or a multi-core board could ever be a safety image. Containment keeps the soundness, because a
  contained premise cannot reach another component's bound.
- **Accept declared premises without containment.** That is `unsafe` with no encapsulation: one wrong
  premise invalidates every bound on its core. It is the position the user's ruling rejected.
- **Global scheduling inside the profile from the start.** Global fixed-priority analysis is sound but
  pessimistic, and none is implemented here yet. The profile admits a global cluster once its analysis exists,
  rather than requiring partitioning forever.
- **A bespoke code analyser instead of rustc and LLVM.** It would re-implement macro expansion, name resolution
  and a call graph that both compilers already compute, and drift from them. The user approved using their
  infrastructure.

## Open questions

1. **Where premises are declared.** (a) A `premises:` table in the contract for code facts, plus the board
   timing profile and the RMW descriptor for theirs (D2). (b) Everything in the contract. Recommended: (a). A
   board fact belongs to the board and is shared by every image on it; a contract fact belongs to the node.
   The `premises:` key is a grammar proposal to ros-launch-manifest.
2. **Whether containment is required, or one option.** (a) Required for every declared premise on a safety
   image. (b) Also accept a premise backed by `static` evidence without a budget, since a proved bound needs no
   enforcement. Recommended: (b). A statically analysed execution time is a bound, not an assumption, so
   demanding a budget for it adds overhead without adding soundness. `measured` and weaker still need a budget.
3. **The rustc front end's form.** (a) A `rustc_driver` lint pass run by `nros build` on each Rust image.
   (b) Lints in a library loaded through Dylint, which is itself a `rustc_driver` harness. Recommended: (a) for
   the build, so the driver controls which crates are walked and the findings arrive in the one diagnostic
   stream; the lint code is written so Dylint can load the same passes for editors. A narrower precedent,
   dtolnay's `no-panic`, proves the absence of a panic path at link time and shows the shape of a check the
   linker can settle.
4. **The LLVM front end's first scope.** (a) Stack depth and the call graph first (the measured stack floor
   already exists to check against). (b) Loop bounds and WCET inputs first. Recommended: (a). Stack depth is
   decidable from per-function sizes and the call graph, and it has an oracle in the measured floors; loop
   bounds need annotations for most real loops. `cargo-call-stack` already combines rustc's stack sizes with
   the LLVM call graph for embedded Rust, so the first step is to adopt it, not to write one. For loop bounds
   and WCET inputs later, platin (from T-CREST) carries flow facts from LLVM IR down to machine code.
5. **The interference premise on a board that states none.** (a) Refuse a multi-core safety image until the
   board states one (D4). (b) Accept it with the execution times measured under stress as the default backing.
   Recommended: (a), with (b) as the documented way to state one, so a board author does the measurement once
   and every image on that board inherits it.

## Design background

**Novelty.** To our knowledge, no prior work combines an analysable subset with assumptions that are ranked by
evidence and contained by enforced budgets. The pieces exist separately, as below; this RFC's contribution is to
put them behind one boundary, in one compiler, with the safe/unsafe vocabulary Rust users already know.

- **Rust's safety contract:** R. Jung, J.-H. Jourdan, R. Krebbers and D. Dreyer, "RustBelt: Securing the
  Foundations of the Rust Programming Language", POPL 2018.
- **Analysable subsets.**
  - A. Burns, B. Dobbing and G. Romanski, "The Ravenscar Tasking Profile for High Integrity Real-Time
    Programs", Ada-Europe 1998.
  - Its multiprocessor form: F. Chouteau and J. F. Ruiz, "Design and Implementation of a Ravenscar Extension
    for Multiprocessors", Ada-Europe 2011 (LNCS 6652), fully partitioned, which Ada 2012 adopted.
  - Ada 2022's Jorvik profile, which relaxes some Ravenscar restrictions and adds CPU affinity for protected
    objects.
  - A. Burns, A. Wellings and H. Malik, "TTF-Ravenscar", Ada Letters 2013.
  - RTIC: V. Kruglyak and P. Lindgren, "Real-time for the masses, step 1", SIES 2013, on T. Baker's stack
    resource policy (Real-Time Systems 3(1), 1991), with resource ceilings computed at compile time.
  - Multicore RTIC: Z. Madaoui, "Modular and Multicore RTIC", master's thesis, Tampere University, 2024.
- **Verified analysis and certificates.**
  - M. Maida, S. Bozhko and B. Brandenburg, "Foundational Response-Time Analysis as Explainable Evidence of
    Timeliness" (POET), ECRTS 2022. The analysis emits a certificate per task that Rocq checks against Prosa,
    so the analyser need not be trusted. It is the model for a per-image certificate here. Prosa's verified
    analyses also have Python implementations (pyRTA) that could serve as oracles for `sched::rta`.
  - K. Bedarkar, L. Elbeheiry, M. Sammler, L. Gäher, B. Brandenburg, D. Dreyer and D. Garg, "RefinedProsa:
    Connecting Response-Time Analysis with C Verification for Interrupt-Free Schedulers", PLDI 2025. It
    connects RefinedC proofs of a non-preemptive, fixed-priority, interrupt-free C scheduler (Rössl) to Prosa's
    analysis. That is close to nano-ros's executor shape, and the nearest precedent for proving the executor
    realizes the model, a step beyond #6472's regression test (with Verus in place of RefinedC).
- **Multiprocessor scheduling and locking.**
  - M. Bertogna and M. Cirinei, "Response-Time Analysis for Globally Scheduled Symmetric Multiprocessor
    Platforms", RTSS 2007.
  - A. Burns and A. Wellings, "A Schedulability Compatible Multiprocessor Resource Sharing Protocol" (MrsP),
    ECRTS 2013.
  - R. Rajkumar's MPCP, ICDCS 1990.
  - A. Block et al., "A Flexible Real-Time Locking Protocol for Multiprocessors" (FMLP), RTCSA 2007.
  - B. Brandenburg and J. Anderson, "Optimality Results for Multiprocessor Real-Time Locking" (OMLP), RTSS 2010.
- **Temporal isolation and assurance levels.**
  - L. Abeni and G. Buttazzo, "Integrating Multimedia Applications in Hard Real-Time Systems" (CBS), RTSS 1998.
  - I. Shin and I. Lee, "Periodic Resource Model for Compositional Real-Time Guarantees", RTSS 2003.
  - AUTOSAR OS timing protection: per-task execution budgets, enforced by the OS, the industrial precedent for
    a budget-contained execution time.
  - S. Vestal, "Preemptive Scheduling of Multi-criticality Systems with Varying Degrees of Execution Time
    Assurance", RTSS 2007: one execution time per assurance level, the nearest analogue of the evidence levels
    here. The difference is that Vestal's levels choose which bound to use, while ours record why a bound is
    believed.
  - Probabilistic evidence: L. Cucu-Grosjean et al., "Measurement-Based Probabilistic Timing Analysis for
    Multi-path Programs" (MBPTA), ECRTS 2012.
  - Assume-guarantee contracts in general: A. Benveniste et al., "Contracts for System Design", Foundations and
    Trends in EDA 12(2-3), 2018.
- **Cross-core data.**
  - T. Henzinger, B. Horowitz and C. Kirsch, "Giotto: A Time-Triggered Language for Embedded Programming",
    Proc. IEEE 91(1), 2003.
  - M. Becker, D. Dasari, S. Mubeen, M. Behnam and T. Nolte, "End-to-End Timing Analysis of Cause-Effect
    Chains in Automotive Embedded Systems", JSA 80, 2017.
- **Shared hardware.**
  - H. Yun, G. Yao, R. Pellizzoni, M. Caccamo and L. Sha, "MemGuard", RTAS 2013.
  - R. Pellizzoni et al., "A Predictable Execution Model for COTS-Based Embedded Systems" (PREM), RTAS 2011.
  - S. Altmeyer, R. Davis, L. Indrusiak, C. Maiza, V. Nelis and J. Reineke, "A Generic and Compositional
    Framework for Multicore Response Time Analysis", RTNS 2015, extended in Real-Time Systems 2018.
  - Cache colouring as hypervisors ship it (Bao, Jailhouse).
  - Certification guidance: FAA CAST-32A (2016) and its successor EASA AMC 20-193.
- **ROS 2 executors.**
  - H. Teper, D. Kuhse, M. Günzel, G. von der Brüggen, F. Howar and J.-J. Chen, "Thread Carefully: Preventing
    Starvation in the ROS 2 Multithreaded Executor", EMSOFT 2024, published in IEEE TCAD 43(11), 2024.
  - H. Teper, O. Bell, M. Günzel, C. Gill and J.-J. Chen, "Reconciling ROS 2 with Classical Real-Time
    Scheduling of Periodic Tasks", RTAS 2025 (arXiv 2408.03696, as "Bridging the Gap..."): an events executor
    that classical non-preemptive fixed-priority analysis applies to.
- **Code analysis.**
  - Clippy and Dylint (rustc lint passes through `rustc_driver`).
  - dtolnay's `no-panic`.
  - `cargo-call-stack` (stack sizes over the LLVM call graph) and rustc's `-Z emit-stack-sizes`.
  - LLVM scalar evolution.
  - platin (T-CREST) for LLVM-level flow facts.
  - The aiT and OTAWA WCET analysers.
  - Resource-bound analysis for functional programs (RaML), as the static end of the same spectrum.

## Changelog

- 2026-12-13: related work widened from a survey the user asked for (verified citations; POET, RefinedProsa,
  Jorvik, multicore RTIC, AUTOSAR timing protection, Vestal, MBPTA, the RTAS 2025 executor paper); novelty
  claimed only to our knowledge.
- 2026-12-13: drafted, from the user's direction of 2026-12-12 (relayed by the manager session): the
  analysable profile as the safe subset, declared premises as `unsafe`, containment by enforced budgets,
  shared hardware as a board premise, and rustc and LLVM as front ends, inside RFC-0151's architecture.
