---
rfc: 0151
title: "The real-time compiler: layered IRs from launch and contract to RTOS, analyses attached per level, one diagnostic stream"
status: Accepted
area: build-toolchain-codegen
since: 2026-12
last-reviewed: 2026-12-26
tracked-by: ["#6300"]
amends: [0129]
supersedes: []
superseded-by: null
---

# RFC-0151 — The real-time compiler

**Status:** Draft (2026-12-11). The direction comes from the user (2026-12-11): build the path from launch
and contract to RTOS "in a layered or modular manner like compilers", with an IR level at which each
translation and each analysis attaches, meeting every conventional real-time analysis and folding all of them
into compile errors and warnings. **The user approved the design direction on 2026-12-11.** The RFC stays
Draft: Q1 is settled by D12; the other decisions, Q2 to Q6 at the end, are still open.

Work: tracked by [#6300](https://github.com/nano-ros-project/nano-ros/issues/6300) and its sub-issues.

## Summary

The build already compiles a system: from launch files, contracts and `system.toml` it produces RTOS sched
tasks, priorities, monitor rows and sizes, and on the way it checks QoS agreement, fault reactions, FTTI
budgets, blocking calls, preemption levels, realization and, now, response times. RFC-0150 states WHAT that
derivation computes, as steps S1 to S8 with artifacts M0 to M8. This RFC states HOW it is organised: as a
compiler with five explicit intermediate representations, each with its own invariants, a fixed set of
lowerings between them, analyses registered as passes on the level whose facts they need, and one stream of
coded diagnostics with source locations, whose severity is a lint level the image can set rather than a
choice each pass makes. It also places, level by level, the conventional real-time analyses the derivation
does not yet perform, and the inspection and visualisation views real-time engineers expect (response-time
tables, worst-case timelines in Perfetto beside the run-time trace, chain waterfalls, arrival curves,
sensitivity, an AMALTHEA export), all drawn from the same pass results as the verdicts. From RTEMS and the work around it (MrsP, clustered
scheduling, the rate monotonic manager, ESA's TASTE toolchain and RTEMS qualification), the Ravenscar profile,
and overhead-aware analysis (LITMUS^RT), it takes shared resources with named protocols, scheduler clusters, an
analysable profile checked as a lint group, a decomposed and measured overhead model, per-mode analysis,
run-time counters, and rules traced to generated validation tests (D13 to D17). Every choice is argued against
its alternatives in "Design rationale".

The model is rustc's: source, AST, HIR, THIR, MIR, LLVM IR, machine code, where name resolution needs the
HIR, type checking the THIR, the borrow checker the MIR, and optimisation the LLVM IR. Each analysis runs where
its facts first exist and no earlier; each diagnostic points at the source the user wrote, however many
lowerings it passed through.

## Motivation

### What exists

The analyses exist, and most are good. They are not organised:

- **One function does everything.** `derive::derive_sched_tasks_with_caps` runs S1 (callback records), S2
  (dispatch), S4 and S5 (ranks and levels), S6 (realization) and the safety refusals in one body of about
  1,900 lines. Adding an analysis means editing it, and its order is whatever that body does.
- **Three roads call it.** `codegen entry`, `codegen-system` (through `derive_execution_in_plan`) and the
  `nros::main!` macro each call the derivation and each decide what to do with its result. Making the safety
  refusal stop the build (#6264) needed the same change in all three.
- **Four diagnostic shapes.** A failure is a `bail!` string, a `Degradation` line, a `refusals` list or a
  printed warning. Until #6296 one class printed "would refuse this build" and built anyway. Severity is
  decided by the pass that found the problem, so the same fact is an error on one road and a line of output on
  another.
- **Most diagnostics have no source location.** RFC-0129 D7 gave `system.toml` and `nros-board.toml` refusals
  a location. A finding about a contract, a launch file or a derived level names an identifier
  (`/control_node/loop`, `level 1 on core 0`) and leaves the user to find where it came from.
- **The artifacts are invisible.** M1 to M8 exist as Rust values for the length of one call. Nobody can read
  the derived levels or the response-time table of an image except through a test.
- **Some analyses are not wired.** `rta::analyse` (S7.R1 to S7.R5) is merged and called by nothing; the
  arrival model and S7 are not iterated together (the S3/S7 fixed point); chain composition (S7.R6, S7.R7) and
  the miss and drop rules (S7.R8, S7.R9) are not written.

### What the conventional analyses need that we do not have

A survey of the academic and industrial practice (2026-12-11) found eleven analyses that a real-time build is
normally expected to perform and that RFC-0150 does not yet state, or states only as an unchecked assumption.
They are listed in D8 with the level each belongs to. Three can make a "meets" verdict unsafe today:
interrupt interference, self-suspension, and locks held inside the RMW libraries. One, queue overflow under a
burst, is the largest hole in the delivery-rate guarantee.

They cannot be added well into the present shape. Each needs facts from a specific point of the lowering (an
interrupt's rate is a board fact, a lock's protocol is a realization fact, a queue's depth is a QoS fact),
each must report in the same voice as the rest, and each must stop a safety image's build and only warn on
other images. That is what a compiler's structure provides.

## Design

### D1 — Five levels of IR

| Level | Name | Analogue in rustc | Content | Produced by |
| --- | --- | --- | --- | --- |
| L0 | Source | source and AST | launch files, contracts (ros-launch-manifest YAML), `system.toml`, board descriptors, RMW profiles, WCET profiles | the parsers |
| L1 | System IR (SIR) | HIR | the resolved SystemModel (RFC-0050): names fully qualified, arguments bound, conditions gone, contracts attached | play_launch's resolver, plus the image's own configuration |
| L2 | Timing IR (TIR) | THIR | the timing semantics, independent of any kernel: callbacks with release, deadline and C with its evidence; paths and chains; the topic graph; each hop as a list of component kinds with their profiles (RFC-0150 M1 and the platform-agnostic half of M3) | lowering L1 to L2 |
| L3 | Dispatch IR (DIR) | MIR | the dispatch structure, target-shaped but kernel-agnostic: groups, sched tasks, scheduler clusters (D14), preemption levels, ranks, the NP relation, budgets, shared resources with their protocols and the callbacks that take them (D13), and the points where a callback can suspend (RFC-0150 M2 and M5) | lowering L2 to L3 for one target's capability record |
| L4 | Realized IR (RIR) | LLVM IR | the kernel-level realization: priorities, scheduling classes, servers, the tick, interrupt sources, the decomposed kernel overheads (D9), caches, shared hardware between cores, clock synchronisation, each RMW component as realized on this board (RFC-0150 M6) | lowering L3 to L4 with the board's and port's facts |
| L5 | Artifacts | machine code | sched task tables, monitor rows, executor and pool sizes, the sizing descriptor, generated entry code | the code generators |

A level is a set of Rust types in one module, with a validator (D2). The levels are a refinement of RFC-0150's
artifacts, not new content: M1 becomes TIR, M2 and M5 become DIR, M6 becomes RIR. M7 (verdicts) and M8 (the
assurance plan) are not levels; they are analysis results, held beside the level that produced them (D3).

Two properties make the layering useful:

- **Each level adds one kind of fact.** TIR adds timing semantics to the system. DIR adds the dispatch
  decisions. RIR adds the target. An analysis that needs only timing semantics (a chain's latency requirement
  against the sum of its deadlines) runs on TIR and gives the same answer for every target. One that needs the
  tick runs on RIR.
- **Modes are separate lowerings, not a level.** An image with operating modes (lifecycle states, fallback
  levels, a degraded mode) lowers L2 once per mode and analyses each, plus each transition (D16).
- **Lowering is a function of the level above plus named inputs.** L2 to L3 takes the target's capability
  record. L3 to L4 takes the board's facts and the RMW profile. Nothing else enters, so two images that differ
  only in the board share everything above L3. That is what makes per-level emission (D7) and, later, caching
  possible.

### D2 — Each level has invariants, checked by a validator

Like MIR validation in rustc, each level has a validator that runs after the lowering that produced it, in
debug builds and in tests always, and in release builds behind a flag. A failed validation is a bug in the
compiler, not in the user's system, and is reported as one (an internal compiler error, with its own
diagnostic code and a request to report it). Examples:

- TIR: every callback has exactly one release, every path's callbacks exist, every chain is a sequence of
  paths connected by topics, and no C is zero (an absent C is `None`).
- DIR: every mutually exclusive group lies in one level on one core (P-group), every callback has a level and
  a rank, and NP is consistent with the levels.
- RIR: every level has a realized priority, every server's budget satisfies `0 < Q ≤ P`, and every
  interference source has a rate.

Invariants that RFC-0150 states as preconditions (P-group, P-lock) become validator checks or analyses rather
than sentences in a module doc. Before the RFC-0150 S7 review, the response-time code said "the caller must
have checked P-lock"; under this design nothing can call it on an IR where P-lock was not checked.

### D3 — Analyses are passes on a level

An analysis is a pass: a function from one level (and the results of named earlier passes) to a result and a
list of diagnostics. Passes declare what they read:

```rust
pub struct Pass {
    pub name: &'static str,          // "rta", "queue-backlog", "isr-interference"
    pub level: Level,                // the level whose facts it needs
    pub needs: &'static [&'static str], // passes whose results it reads
    pub run: fn(&Ir, &Results, &mut Diagnostics) -> Box<dyn Any>,
}
```

A pass manager runs them in dependency order and stores each result. A pass cannot change the IR; only a
lowering produces a level. That rule keeps every analysis independent of the others' side effects. It is the
rule that lets a new analysis (one of D8's) be added in one file.

**Fixed points are passes too.** The S3/S7 iteration (arrival jitter needs response times, response times
need arrivals) is one pass on RIR that runs both computations to their least fixed point. The pass manager
needs no cycle support: the cycle is inside one pass, which states its bound and stops at it (RFC-0150 L3.2).

**Errors stop lowering, not analysis.** As in rustc, every pass on a level runs, so the user sees every
problem at that level at once. If any diagnostic at that level is an error, lowering stops there, and the
levels below are not built. An error at L2 (a chain whose own deadlines exceed its latency) is reported
without waiting for a target.

A hand-written pass manager is enough: the pass count is in the tens, and the whole compilation takes
milliseconds. A query system with memoisation and incremental reuse (rustc's, or the `salsa` crate) is a later
option if `nros check` in an editor needs it (open question Q2).

### D4 — One diagnostic stream, with lint levels

Every pass reports through one type, so every finding has a stable code and `nros explain` text. The type is
rlm's `ros_launch_manifest_check::Diagnostic`, which play_launch already uses (joint note, section 6), extended
where it lacks a field below; nano-ros's codes stay defined in RFC-0129's `nros-diagnostics`, with the `NROS-`
prefix (D12). The fields it needs:

```rust
pub struct Diagnostic {
    pub code: Diag,                  // RFC-0129: the definition, its lint name and default level
    pub message: String,
    pub primary: Origin,             // D5: where the user wrote the thing this is about
    pub secondary: Vec<(Origin, String)>, // "the board states this", "the contract requires this"
    pub notes: Vec<String>,          // the terms of a bound, the trace that misses
    pub help: Option<String>,        // what to change
    pub evidence: Option<Evidence>,  // the weakest evidence the finding used (RFC-0150 P3)
}
```

**Severity is a lint level, not the pass's choice.** Each diagnostic definition has a lint name and a default
level, as rustc's lints do: `forbid`, `deny`, `warn` or `allow`. The image's level for each lint comes from, in
order:

1. a `[lints]` table in the image's `system.toml` (the same shape as Cargo's `[lints]`);
2. the image's integrity profile (RFC-0150 section 7.3): a safety image (one whose contract supervises a
   deadline) raises a defined set of lints to `deny`: `rt-unbounded-release`, `rt-deadline-infeasible`,
   `rt-premise` and `rt-realization` (Q8);
3. the lint's default.

Some findings are not lints. A response-time bound above a deadline that the contract marks as hard, or a
safety refusal, is a hard error that no table can lower, as a type error is in rustc. The lints are the
findings where the user may reasonably accept the risk: an unanalysable callback on an image that supervises
nothing, a gap in the stated facts, a bound that is met with a small margin.

**The analysable profile is a lint group** (D15): one name for the restrictions under which the analysis is
sound, so a safety image denies the group instead of listing its lints.

This removes the four shapes listed in the motivation. "Would refuse this build" cannot exist: a finding is an
error or it is not. And the decision that #6264 had to make three times is made once, by the level.

**Grouping.** Several findings about one thing (a level that misses on two dimensions, a chain whose three
hops are each unbounded) render as one group, as RFC-0129 D7 already allows.

### D5 — Every IR node carries its origin

A diagnostic is useful only if it points at what the user wrote. Every node at every level carries an `Origin`:
the source file and key path it came from (`contracts.node_paths./ctrl/loop.max_latency_ms`,
`system.toml: sched_tasks.pin.priority`), and, for a derived node, the origins it was derived from. A level
derived from three callbacks has three origins; a hop's delay bound has the origins of its endpoints and of
the board facts it used.

Locations are resolved only when a diagnostic is printed, as RFC-0129 D7 already does for `system.toml`: the
CLI keeps each file's text, and `locate(key_path)` re-reads it to find the line and column. The IR structures
carry key paths, not line numbers, so no serde structure changes and the cost falls only on the error path.

A derived node's diagnostic renders like a macro backtrace in rustc: the primary location is the line the
user can change, and each lowering step that carried it there is a note ("this callback runs at level 1,
derived from the rank of `/ctrl/loop` (here) and the group binding (here)").

This needs one thing that does not exist: the SystemModel's contract part must keep the key path and file of
each contract entry it resolved. That is a proposal to ros-launch-manifest (Q4). Until it lands, contract
findings carry the key path alone, which is still better than an identifier.

### D6 — One driver

```rust
pub fn compile(inputs: &Inputs, target: &Target, opts: &Options) -> Compilation;

pub struct Compilation {
    pub artifacts: Option<Artifacts>,   // None when any level stopped with an error
    pub diagnostics: Vec<Diagnostic>,
    pub ir: Dumps,                      // the levels that were built, for --emit
}
```

The three roads, `nros check` and the tests call this one function. Each road only renders: the CLI prints
rustc-style text, the `nros::main!` macro turns each error into a `compile_error!` spanned on the macro's
argument (with the source location in the message, since a proc macro cannot point into a YAML file), and the
CMake and west roads print through the CLI they already invoke. No road decides severity, filters a
diagnostic, or calls a pass.

**One model for analysis and for code.** The artifacts are generated from the same L4 the verdicts were
computed on, in the same `compile()` call. No view, export or external tool derives its own task set: an
AMALTHEA, Cheddar or MAST export (D10) is written from RIR, never rebuilt from the source. ESA's TASTE toolchain
follows the same rule, generating its schedulability models from the AADL model its code generator reads; a
second derivation is how two answers about one system arise (rlm's design issue 52).

### D7 — Every level can be emitted

`nros build --emit=tir,dir,rir,report` (and the same flag on `nros check`) prints each level as readable
text, as `rustc --emit=mir` and `-Zunpretty` do. The response-time table, the derived levels and the
realization are things a reviewer needs to read; today only a test can. The `report` is RFC-0150's M8, the
assurance plan, written once per image.

*Amended 2026-12-14 (M2-2b).* Every `compile()` writes every level, and the report, as versioned JSON to
`nros/rt/<image>.<level>.json` in the build, write-if-changed; `--emit` renders the text from those files on
the CLI side. Writing always means no request has to reach the compiler: an environment variable or flag
carried into a build is a request no rebuild edge carries, so a build that was already current would answer
it with nothing. Measured on the derived-sched-tasks fixture (4 callbacks): about 11.6 KB of JSON and about
0.3 ms a bake. A road marks an image's levels pending when it starts and clears the mark when it writes or
clears them, so levels a run left after stopping before the compiler are rendered flagged as from an earlier
run, never as current; the levels themselves stay, so an unchanged level keeps its timestamp. (An input digest
in each file was considered: printed, it still leaves the reader to tell whether it is current, since the
renderer has no current digest to compare it with; the mark answers that.)

*Amended 2026-12-24 (#7587).* The tir level records `model_sha256`, the sha256 of the SystemModel file the
levels were derived from (`null` when the road read none). This is not the rejected input digest: it answers
another reader's question, "is this the model these levels came from?", and that reader has the model in hand
to hash. The trace reducer (#7073) joins a capture's handles to callback records through a model, and refuses
one whose hash is not the levels'. The fact stays on the nano-ros side, so rlm's model needs no image field
(RFC-0060's 2026-10-10 amendment).

The level files are read outside Rust, so an enum value in them has a wire name of its own, never serde's
default of the Rust variant name: a value without data is a snake_case string (`"declared"`,
`"mutually_exclusive"`), and a value with data is an object whose `kind` is its snake_case name
(`{"kind": "meets", "r_us": 2000}`). Renaming a variant then cannot change a file; changing a wire name is a
renamed field and raises the version, which is why the format is 2: format 1 spelled enums by their Rust
names, and some in kebab-case. The views refuse a level of another format and say to rebuild, since an older
nros may have left it in the build. A test walks every type the levels serialise, from their roots through
each field, and refuses an enum whose values are not snake_case, or one with data that is not tagged by
`kind`; the emission test refuses a level that carries a Rust variant name.

The `nros::main!` road writes no levels **from the macro**: a proc macro is expanded by every tool that reads
the crate (a language server, `cargo check`), in parallel and with no build directory of its own, so nothing
it wrote would be the build's. Writing them for that road from the CLI (`nros build` and `nros check` running
`compile()` over the same inputs, which the deterministic driver makes byte-identical to the macro's) is open,
tracked by #6645. Until then a safety image on that road has no report, which is a premise gap, not
silence.

The text format is stable within a release, so a reviewer can diff two builds of one image. It is not an
interchange format; nothing parses it.

### D8 — Where each analysis attaches

Existing analyses move into passes on the level they need. The missing ones from the 2026-12-11 survey are
placed where their facts first exist. "Gap" marks an analysis RFC-0150 does not yet state.

| Analysis | Level | Status | Default when it fails | Notes and references |
| --- | --- | --- | --- | --- |
| Contract well-formedness, QoS agreement, fault-reaction agreement | L1 | exists, not a pass: `qos_agreement`, `violation_agreement`, run by the driver's contract check and `nros::main!` | error (NROS-0049, NROS-0051) | L1 is rlm's level (D12); a pass manager at L1 waits on rlm's |
| Endpoint inventory join | L1 | exists, not a pass: `nros-node` `declared_inventory` (RFC-0150 §9.18) | error | it runs where the build observes the endpoints, before any level exists |
| Release classification (S1) | L2 | exists (`callback_record`); pass `out-of-analysis` reports what it leaves out | unanalysable: lint (NROS-0022, NROS-0023) | a release derived later goes to the fixed point (#6812) |
| Chain well-formedness and necessary latency check (Σ D ≤ L) | L2 | partial: NROS-0024 `RtDeadlineInfeasible`, no pass of its own | error | the sufficient check is `chain-compose` at L4; the necessary one stays partial until rlm's L2 owns chains (D12) |
| FTTI against declared latencies | L2 | exists, not a pass: rlm and `ftti_budget`, run by the contract monitors | error (NROS-0050) | the realized check is the pass `ftti-realized` below |
| Utilisation, necessary per core | L3 | partial (`levels` C + B ≤ D) | error | the exact test is `rta`; a per-core utilisation bound adds nothing a verdict does not, so no pass is planned |
| Queue backlog against depth | L4 | exists inside `rta`: a KEEP_LAST queue is held to the backlog its arrivals build (gap `queue-depth`) | premise (`rt-premise`): deny on safety | #6304. It is at L4, not L2 as first placed, because the backlog needs the release jitter the fixed point derives |
| Groups, exclusion, levels, ranks (S2, S4, S5) | L3 | exists (`levels`, `entry_groups`, `callback_rank`), checked by each level's validator | error (NROS-0025, NROS-0031) | lowering, not a pass: the levels are what a pass reads |
| Blocking from levels B(κ) | L3 | exists (`levels::blocking`) | | |
| Blocking from shared resources | L4 | partial, inside `rta`: the RMW's locks with their protocol and longest hold (D13); the analysable profile's `rt-profile-lock-protocol` and `rt-profile-pass-lock` | premise; deny on safety (`nros::analysable`) | #6303, #6456. Exclusive groups, drivers and cross-core (`MrsP`) locks are not yet named resources |
| Self-suspension | L4 | exists inside `rta`: a mid-run wait counts as computation (`Suspension`); `rt-profile-suspension` | premise; deny on safety | #6302. No suspension-aware analysis: an unbounded wait is refused |
| Level order search (S5.R12, Audsley) | L3 | exists (`levels::audsley_order`), tried when the chain-aware order misses | | #6152 |
| Sensitivity and slack | L4 | exists, not a pass: `sensitivity`, run from placement on the accepted placement | note: `rt-headroom` (NROS-0030) under a fifth of C | #6310. The headroom reaches the level files and the sensitivity view in M6 (#6330) |
| Realization outcomes per dimension (S6) | L4 | exists (`realization`) | refusal on safety (NROS-0026, NROS-0048) | lowering, not a pass: it is how L4 is built |
| Interrupt interference | L4 | exists inside `rta`: each source a top-priority sporadic task (gap `interrupts`); `rt-profile-interrupts` | unanalysable until stated | #6301 |
| Tick granularity | L4 | exists inside `rta` and the fixed point: a timer release is widened by the tick, and an unstated tick is missing (gap `tick`) | premise | #6305 |
| Cache-related preemption delay | L4 | exists inside `rta`: the board's `crpd_us`, charged per preemption | (adds to C) | #6306; zero on a cache-less core, stated so |
| Interference between cores | L4 | gap, stated on every verdict of a multi-core image (`core-interference`) | stated precondition | #6307 (open). The bound itself (shared bus, memory, DMA, cross-core locks) is not written; clusters are D14 |
| Response time (S7.R1 to S7.R5) | L4 | pass `rta`, on the arrivals `fixed-point` settled | miss: error on a hard deadline (NROS-0047, NROS-0052) | |
| S3/S7 fixed point | L4 | pass `fixed-point` | unbounded release (NROS-0022) | #6648, #6649 |
| Hop delay and loss (S3, §6.7a) | L4 | pass `hop-bounds` (`transport_delay`, `can_bus`, `guard_hops`) | (NROS-0046) | |
| Clock offset between devices | L4 | partial: `clock_offset`, `Rir.clock_offsets`, charged by `ftti-realized` | premise (`clock-offset`) | #6308. Composing it into a chain's latency per S7.R6 is rlm's, not written |
| Chain latency, data age, reaction time (S7.R6, S7.R7) | L4 | pass `chain-compose`: one bound answers reaction time and data age | error on a stated latency (NROS-0037, NROS-0038, NROS-0039) | #6650; the waterfall view is M5 (#6329) |
| Miss and drop rules, (m, K) (S7.R8, S7.R9) | L4 | per callback inside `rta` (S7.R8-wh); on a chain in `chain-compose` (M5, #6329) | error on a stated requirement | a chain's loss is stated in time (`max_outage`), which this analysis does not compose |
| Start-up and mode-change horizon | L4, per mode (D16) | pass `horizons`; the mode side uses the union analysis until per-mode lowering | premise (`startup`, `mode-change`) | #6309; per-mode lowering is #6599 (open) |
| Fault detection plus reaction within FTTI, with realized latencies | L4 | pass `ftti-realized` | error (NROS-0032) | #6311, #6586 |
| Assurance plan (S8) | report | not written | | M8 |
| Sizing, stack and memory | L5 | exists, not a pass: the sizing descriptor, `executor_sizing`, stack floors | error (NROS-0021) | it runs on the build's own road, after the analysis |

Every row above is a pass, runs inside a named pass, or says why it is not one. The **Level** column is where a row's
facts first exist; today every pass but `out-of-analysis` and `merge-semantics` (L2) runs at L4.
*Audited 2026-12-23 (M6, #6330).*

Two placements are deliberate. **RTA is at L4, not L3**: its input includes the tick, interrupts and the
decomposed kernel overheads (D9), which are realization facts (RFC-0150 S7's input already includes M6).
**Queue backlog is at L2**: it needs only arrival curves and QoS depth, which are timing facts, so it reports
the same for every target, and a user sees it before choosing a board.

A missing fact is never zero (RFC-0150 P2). An interference source with no stated rate makes the verdicts that
depend on it `Unanalysable`, which is a lint at its image's level, not a silent omission.

### D9 — The target is a fact record

L3 to L4 lowering reads one record per target, as rustc reads a target specification: the kernel's
capabilities (the present `SchedCaps`), its tick and its kernel overheads (decomposed, below), its interrupt sources with their C
and rate or the rule that derives the rate, its caches and preemption cost, its cores and the hardware they
share, and the clock synchronisation bound when the image spans devices. Each field is stated, measured or
absent, with the evidence levels of RFC-0150 §6.7. The board descriptor and the port provide them; nothing in
a pass hard-codes one.

**Overheads are decomposed, not one number.** Today a board states one "kernel overhead per release". That
cannot be checked against a measurement, and it hides which mechanism costs what. Following overhead-aware
analysis (Brandenburg; LITMUS^RT with Feather-Trace), the record states each kernel overhead separately:

| Term | Charged |
| --- | --- |
| release (timer or event to ready) | once per job |
| scheduling decision | once per job, and once per preemption |
| context switch | twice per preemption (out and back) |
| tick handler | as a top-level interferer at the tick rate |
| interrupt entry and exit | once per interrupt, beside the handler's own C |
| inter-processor interrupt | once per cross-core release |
| cache-related preemption delay | once per preemption, on cores with caches |

The response-time equation charges each term where it occurs. One number per release over-charges cheap releases
and under-charges preemption-heavy ones.

**Facts are measured by an in-tree suite, on the board.** Each term has a benchmark in an in-tree timing suite,
the way RTEMS's validation tests measure its kernel. Running the suite on a board writes that board's timing
profile, with the run's identity, the build and the load (Q5). A measured overhead holds only under the
conditions it was measured in, so the profile records them: a measured profile must carry its run and its
conditions record (`RunConditions` in the timing profile), and a verdict that rests on a measured term names
the run. How each term is charged in the bound, per job and per preemption, is RFC-0150 S7's `I_os`. RTEMS's qualification makes the same point: a pre-qualified kernel still needs its tests repeated on
the project's own hardware.

The two executor overheads, the contract-monitor check (`monitor_check_us`) and the end-of-pass chores
(`[pass_chores]`), are measured by the executor itself rather than by a separate benchmark, because their cost
depends on what the executor holds. With the `pass-timing-probe` feature (on `nros`, `nros-c` and `nros-cpp`), every
pass brackets both with a counter: the platform clock, or a cycle counter the board installs through
`nros::pass_probe::set_cycle_reader`, stating its width so that a narrow counter's differences are taken
modulo its wrap. The probe keeps the least and greatest reading per executor shape, and prints them as
`NROS_TIMING_V1` lines when the executor closes, or on demand (`rclc_print_timing_report`), for an image that
never stops its executor. The same writer (`scripts/bench/timing-log-to-profile.py`) turns them into the
profile's terms (GitHub #7830, #7905).

### D10 — Inspection and visualisation, in the views real-time engineers already use

A bound nobody can read is not reviewed. Real-time engineers judge a system from a small set of standard
views, the ones that tools such as SymTA/S, Inchron chronSUITE, Vector TA Tool Suite, Cheddar, MAST, SimSo,
Percepio Tracealyzer and Trace Compass all show. The compiler produces each of them from its levels, so a
reviewer sees the same picture whether the image targets Zephyr or ThreadX, and the picture always agrees
with the verdicts, because it is drawn from the same pass results.

**The views.** Each is a pass result rendered, not a separate computation:

| View | What it shows | Familiar from | Drawn from |
| --- | --- | --- | --- |
| Response-time table | per callback: C (with evidence), T or Tmin, J, D, B, R, slack, the rule that gave R, its verdict | MAST, Cheddar, SymTA/S reports | RIR + `rta` |
| Priority and level map | per core: levels, their kernel priorities and classes, the callbacks in each, the reserved bands | RFC-0079's address plan; OSEK/AUTOSAR priority tables | DIR + RIR |
| Utilisation | per core and per level: U, the bound that applies, the headroom | every schedulability tool | DIR + RIR |
| Worst-case timeline | per core, the critical-instant schedule of the busy period that gives each R: releases, preemptions, blocking, the job that misses | Cheddar and SimSo Gantt charts | `rta`, replayed into a schedule |
| Chain waterfall | per cause-effect chain: each callback's R and each hop's [δmin, δmax], summed against the latency requirement, plus data age and reaction time | TA Tool Suite and chronSUITE event chains | chain passes (S7.R6, S7.R7) |
| Arrival and service curves | per hop or queue: the arrival curve, the service curve, the delay and backlog bounds they give, and the queue's depth | network calculus tools (RTC Toolbox, DiscoDNC) | S3 + queue-backlog pass |
| Sensitivity | per callback, the largest C that keeps every verdict; per core, the critical scaling factor (Lehoczky, Sha and Ding 1989) | SymTA/S sensitivity, breakdown utilisation | sensitivity pass |
| Assurance plan | per requirement: its modes, mechanisms and evidence, or the finding | safety cases (ISO 26262, DO-178C) | S8 |

**One timeline viewer for prediction and observation.** RFC-0142 already chose Perfetto for the executor's
run-time trace (`nros trace convert`). The compiler writes its worst-case timeline in the same Perfetto
`TrackEvent` form, with the same tracks (one per core, one per level, one per callback), so a predicted
schedule and a recorded one open in the same viewer, side by side or as two tracks of one trace.

**Comparison of bound and observation.** `nros rt compare <trace>` reads a converted trace and, per callback,
puts the observed maximum response time beside the bound, the way Tracealyzer reports response-time
statistics. Two outcomes matter:

- an observation **above** a bound is a defect in a fact (a C too small, an interrupt not stated), reported
  as an error that names the callback and the job, because the bound was not one;
- the observed maxima are the measurements RFC-0078 records as evidence: comparison feeds the WCET profile,
  with the run's identity, and never replaces a bound with an observation.

**Counters, for when there is no trace.** A full trace is the best evidence and the most expensive. The
executor also keeps, per callback, the statistics RTEMS's rate monotonic manager keeps per period: the job count,
the missed-deadline count, and the minimum, maximum and mean of execution time and response time. They are a few
words of static memory per callback, read over the existing monitor channel. `nros rt compare` accepts them in
place of a trace. An observed maximum response above its bound is the same error with or without a trace, and
the counters reach images that cannot afford tracing.

**Formats.** Each view has a human form and a machine form:

- **a self-contained HTML report** (`nros rt report`, one file with no network access, the tables and charts
  above, and the diagnostics with their origins), for review and for attaching to a pull request;
- **text** (`--emit`, D7), for diffs;
- **JSON** with a versioned schema, for scripts and for the editor (D11);
- **Perfetto** for timelines;
- **Graphviz DOT** for the topic graph, the chain graph and the level graph;
- **an AMALTHEA model** (Eclipse APP4MC), the open exchange format the automotive timing tools read, so a
  team with SymTA/S, chronSUITE or TA Tool Suite can check our bounds with their own tool. Exported data is
  the RIR's: tasks, runnables, priorities, activations, event chains and the target's cores;
- **Cheddar and MAST models**, the two open schedulability analysers that TASTE integrates. They give an
  independent check of our response times (the design evaluation uses it), and a model an academic reviewer
  can open.

**The verbs.** One family, `nros rt`, over the same driver (D6), never a second analysis:

```
nros rt report   [<image>] [--open]                 # the HTML report
nros rt table    [<image>] [--core N] [--json]      # response-time table
nros rt timeline [<image>] --callback <id> -o t.pftrace   # worst-case schedule as Perfetto
nros rt chains   [<image>] [--chain <id>]           # chain waterfalls
nros rt curves   [<image>] --hop <id>               # arrival and service curves
nros rt why      <callback|chain|code>              # the derivation behind one number or finding
nros rt export   [<image>] --format amalthea|cheddar|mast|dot|json
nros rt compare  [<image>] <trace.pftrace|counters>  # observed against bound
```

*Amended 2026-12-14 (M2-3).* The first views are `nros rt table`, `nros rt levels` (the priority and level
map), `nros rt util` and `nros rt report`, each drawn from the level files D7 writes, with `--json` for the
versioned machine form. The response-time verdicts travel in the report's level file, so a view reads files
and never runs the analysis. The formats start in nano-ros, in the `nros-rt-views` crate, and move to
ros-launch-manifest once they settle, the path `rta.rs` took (user ruling). Until the analysis records the
blocking term on its own, the table's B column reads as refused. A view's JSON is versioned on its own
(`nros-rt-view-<name>`), apart from the level JSON it is drawn from, and unlike D7's text it is meant to be
parsed: every value that may be missing has one shape, `{"kind": ..., "value" | "reason": ...}`. The views
show the dispatch level's placement as it records it, which is per node until DIR carries callback groups
(#6668); a node whose groups sit in more than one level has its placement and every utilisation it touches
refused, never counted twice.

*Amended 2026-12-23 (M5, #6329).* `nros rt chains [<image>] [--chain <id>] [--json]` draws the chain
waterfall from the `chain-compose` verdicts, which the report's level file now carries (`chains`, one entry
per input route with its judgement against `max_latency`; `null` when the pass did not run). Per route it
lists each step's terms with their evidence and a running total, the bound against the requirement, and the
verdict: **meets** or **misses** (the bound answers reaction time and data age alike, under the premises it
prints), **not shown** (each gap named with the fact that would close it), **bounded** with no requirement,
or **refused** (the construct and the rule). `nros rt report` gains the same waterfall. A met requirement
emits no finding; the view is where it is stated.

*Amended 2026-12-23 (M6, #6330): `nros rt export`.* `nros rt export [<image>] --format json|dot [--graph
levels|topics|chains] [-o FILE]` writes the levels for other tools. `json` is the four level files in one
document under its own versioned schema (`nros-rt-export`). `dot` is a Graphviz digraph: the **level graph**
(per core, each level with its kernel priority and the callbacks in it, most urgent first), the **topic
graph** (publishing paths, topics, the callbacks they release and the paths those run, a sampled read dashed)
or the **chain graph** (each event chain's input routes, step by step, each hop labelled by its topic). An
image with no merges or no chains gives an empty graph, not an error. `amalthea` is an Eclipse APP4MC
AMALTHEA model (XMI, metamodel 3.3.0): a processing unit per core in a 1 MHz frequency domain, so a C in µs is
that many ticks; a runnable per callback with its stated C; a task per callback calling it, at its level's
kernel priority, with its level as a tag (the executor runs one level on one worker without preemption
inside it, which AMALTHEA's task does not express, so a tool that ignores the tag under-estimates blocking
inside a level, never interference); a periodic stimulus per periodic or sporadic release with its stated
jitter; a fixed-priority scheduler per core; an event chain per chain input route with a reaction constraint
at its `max_latency`. An unstated fact is left out, never written as 0. The tests validate the model against
APP4MC's own XMI schema with `xmllint`; the schema is test data, kept unmodified and out of the published crate.
Cheddar and MAST are not planned in M6.

*Amended 2026-12-23 (M6, #6330): the sensitivity view.* The report level carries `sensitivity`, one entry per
core: for each callback with a stated C whose own verdict holds, the largest C that keeps every verdict that
holds today (#6310's search, RFC-0150 S7.R10), computed once on the task set the fixed point's last round
analysed; `null` when the fixed point did not run. `nros rt sensitivity [<image>] [--json]` shows per row C
with its evidence, that largest C, the headroom in µs and as a share of C, and the callback that misses first,
marking a headroom under a fifth of C as tight (the `rt-headroom` lint's threshold); `nros rt report` gains the
same table. A C no verdict depends on below one hour says so.

*Amended 2026-12-23 (M5, #6329): (m, K) and loss on a chain.* A chain's `miss` requirement (`max` in `in`,
`max_consecutive`) reaches the chain verdict. Under a bound within `max_latency` no job misses (S7.R8: Meets
implies zero misses), so the requirement holds. Under a bound above it, whether at most m of K jobs miss
needs a weakly-hard analysis of the chain, which is not made: the `rt-chain-misses` finding says the
tolerance was not used and every job is taken to miss. With no bound, or no `max_latency` to miss, it is
not shown. S7.R9: the contract states a chain's loss in time since v0.3.48 (`max_outage` on its last
subscriber, a link's `loss`), not as a drop count, so a write the backend may drop is refused naming those
keys and saying that this analysis does not compose them.

*Amended 2026-12-23 (M5, #6329): `nros rt compare`.* `nros rt compare <observed> [<image>] [--json]` reads
a run's per-callback counters as an `nros.rt.observed/1` file (the run's image, commit and source, then per
callback: jobs, missed deadlines, and the maxima of response and execution time) and puts each maximum beside
its bound: R against the verdict's R, C against the C the analysis used, and a missed deadline against a
verdict that meets. Each is **within**, **above** or **no bound** (never a pass). Any **above** stops the
command with `NROS-0066`, naming the callback, the observed value and the bound. A run of another image is
refused. Each observed response time says what it was measured from (`response_from`, the executor's
`ResponseFrom` by name and number: `none` 0, `readiness` 1, `release` 2, `burst_readiness` 3,
`start` 4; a name the tool
does not know, or one whose number disagrees, is refused). From the release it is within or above. Readiness,
and a burst's readiness, are stamped no earlier than an instant the message is proven present (a scan, or the
previous job's end), which may be after it arrived or after a timer's release, and a job measured from its own
`start` (nothing earlier in hand, #7588) is later still; so a response measured from any of these
is a lower bound, under the bound it says nothing (**lower bound only**) and only above is a finding (ruled
2026-12-23, #7073, #7589). Not measured, there is no
response check. R is the response-time analysis's bound, not end to end: time in transport before the
executor sees a message is not in it. A run that lost records (`run.lost_records`, a count of 0 or more: a
ring that overwrote, a gap in a trace capture) above 0 may have missed a larger maximum, so every observation
under its bound is **lower bound only**; a count that is not one is refused. A callback whose row counts
`excluded_jobs` above 0 (jobs the producer saw and could not measure, such as a trace's job cut off by the end of
the capture) gets the same rule for that row alone, and a callback in the document's `refused` list is printed
with its reason instead of as not observed. Only the executor's counters may
leave out the missed-deadline count to mean none; any other source that leaves it out did not count them, and
the comparison says **not measured** (#7073). A producer rounds every time upward (to its clock's resolution, to
whole µs), so an observation over its bound by no more than the run's `rounding_margin_us` (1 µs when unstated)
is **at the bound**: neither within nor a miss. Two halves of this section come later: the executor's counters that
produce the file, and writing the observed maxima into the RFC-0078 profile as evidence.

`nros rt why` is the inspection counterpart of `nros explain`: for one number it prints the terms that made
it (every interfering callback with its count and C, the blocking callback, each hop stage), with each term's
origin (D5), the way `rustc --explain` and a borrow checker's notes walk a user to the cause.

*Amended 2026-12-25 (#7732, Q6): the live design viewer.* Beside the static files, a local read-only viewer
shows the system being built while its sources are edited, without running it. It serves a page on the
user's own machine and draws:

- the graph: nodes, topics, services and actions, each wire marked as declared by a contract or inferred from
  a remap;
- the launch tree: includes, scopes and nodes, each with its file and line;
- the tasks and timing views of this section, read from the same level JSON the static report reads;
- every unstated or refused fact as such, as the static report prints it.

Each element links to the file and line that produced it (D5's origins), and a click opens it in the
user's editor. When a source file is saved, the viewer reruns `nros configure` and the driver (D6). Both do
nothing when their inputs have not changed (RFC-0120's input stamp). It then pushes the new result to the
page. R11 holds unchanged: the viewer renders pass results and computes nothing of its own. A view it needs
that no pass computes is a pass to add first.

It is a nano-ros viewer, not a mode of play_launch's web UI. play_launch's UI monitors a running Linux launch,
and the design facts it would show here are nano-ros's (D12). It reuses that UI's vendored stack (Preact,
htm and signals with no build step; cytoscape with ELK layout), so both look and work alike. A frontend
shared by both projects is left until both viewers exist and the duplication is real.

Out of scope: editing the system from the viewer, talking to a board, and replacing the static report.
A runtime viewer comes later and attaches to the same node identities, so a live board's numbers land on the
same nodes and wires. Its links depend on origins that are still being added: the launch file and line of
each node (#7730), the source line of each C and C++ entity (#7731), project-relative paths (#7713), and
contract origins (Q4). Until each lands, the viewer shows that link as unstated. The command name and the
crate are left to the implementation. The work is tracked by #7733.

### D11 — The editor sees the same diagnostics

Every diagnostic has an origin in a file the user edits (D5), so the same stream can be served to an editor
as language-server diagnostics on `system.toml` and on contract YAML, with hover showing the `nros rt why`
text. This is the last step of the roadmap and needs incremental results (Q2); nothing before it depends on
it.

### D12 — The division between ros-launch-manifest, nano-ros and play_launch

Three repositories compile the same contracts. ros-launch-manifest (rlm) is runtime- and platform-agnostic;
nano-ros realizes a system on an RTOS; play_launch realizes it on Linux. The levels split along that line, so
an analysis that needs no runtime is written once, and the two realizers differ only where their platforms
do. The user ruled every point below on 2026-12-11, taking the recommendation in each case.

| Piece | Owner | Notes |
| --- | --- | --- |
| L0 source, L1 System IR | rlm | as today |
| L2 Timing IR | rlm, as a shared type | holds no executor and no kernel; each realizer lowers it into its own L3 |
| Response-time arithmetic, chain composition, queue backlog | rlm `sched::rta` (play_launch's host-model design) | incubated in nano-ros first (below) |
| `Diagnostic` and origins | rlm | the contract between levels; both realizers report contract findings |
| Pass manager and driver | each realizer | cheap to own twice, costly to coordinate |
| L3 Dispatch IR, L4 Realized IR | each realizer | nano-ros: static executor, levels, kernel servers, tick, interrupts. play_launch: threads, containers, `SCHED_FIFO`, fair server, PREEMPT_RT |
| Target facts | a shared term list in rlm; each realizer's own record | the term list is what the arithmetic needs: interferers, blocking and jitter, each with its premise kind (stated, measured or absent). The record is where those facts come from: nano-ros's per-board timing profile (Q5), play_launch's host model |
| Guarantee vocabulary | rlm's (`SourceKind`, `BudgetLevel`), extended | extended jointly with play_launch, so a bound reads the same everywhere; nano-ros's own evidence and outcome types map onto it |
| View file formats | nano-ros first (`nros-rt-views`), then rlm | HTML report, Perfetto tracks, DOT and AMALTHEA writers over L2 and the results |
| Platform-specific views and tracks | each realizer | added to the shared formats |
| L5 artifacts | each realizer | |

**Decisions, as ruled:**

1. **Response-time arithmetic is incubated in nano-ros, then moved to rlm `sched::rta`.** nano-ros's
   `rta.rs` is the only working copy today. It moves once the S3/S7 fixed point and its interface settle.
   play_launch is told now, so it does not write a third copy.
2. **Framework split.** `Diagnostic` and origins live in rlm; the pass manager and driver live in each
   realizer.
3. **Shared IR levels are L1 and L2.** L3 is where a static RTOS executor and Linux threads part ways.
4. **Target facts:** a shared term list with premise kinds, and each realizer's own record.
5. **Diagnostic codes carry a prefix per layer:** `RLM-` for shared passes, `NROS-` for RTOS, `PL-` for Linux.
   A user sees which layer refused, and `explain` routes by the prefix.
6. **The guarantee vocabulary is rlm's**, extended with nano-ros's classes and decided jointly with
   play_launch (its host-model design leaves the same question open).
7. **View formats are incubated in nano-ros, in `nros-rt-views`, then moved to rlm** once they settle, as
   the response-time arithmetic is (point 1); anything platform-specific stays with its realizer. Ruled
   2026-12-14; it replaces "view formats are in rlm".
8. **The nano-ros side is four crates:**
   - `nros-rt-ir`: L3/L4 types and validators, the boundary that passes cannot reach around;
   - `nros-rt-passes`: RTOS passes and platform terms;
   - `nros-rt-driver`: `compile()`, lint levels, `--emit`;
   - `nros-rt-views`: the `nros rt` verbs, kept out of the CLI's rebuild closure until a verb is used.
9. **They live under `packages/tooling/`:** host-only analysis, std allowed. `packages/core` is moving to
   no-std, and the CLI and the proc macro depend on these crates from there.
10. **Cross-repo changes land through a path override while in development, then a tag bump**, on the same
    ticket. Copying now and deduplicating later is how the two scheduling derivations drifted (rlm's
    `derive` crate exists to undo that).
11. **The shared pieces are designed jointly:** one short design note in rlm covering points 1 to 7, signed
    off by both realizers before any code moves.

**The joint note** is on ros-launch-manifest main as
[the shared timing analysis note](https://github.com/nano-ros-project/ros-launch-manifest/blob/76a6cd5/docs/design/shared-timing-analysis.md).
It was proposed on 2026-12-11 and revised after the play_launch session's review the same day. **All nine of
its questions are signed off by both realizers** (2026-12-12, recorded at 76a6cd5): nano-ros for questions 1
to 6 at 6f6bce1 and 7 to 9 at e041510, play_launch for 1 to 9 at f5de540. The note's hold on moving code is
lifted. It settles:

- **Alignment with play_launch's host-model and response-time design** (its §5.7): pure arithmetic in rlm
  `sched::rta`, the Linux terms and task-set builder in play_launch, nano-ros's RTOS terms and builder as the
  counterpart.
- **`PosixHost` stays in play_launch.** Only the derived terms, with their premises, reach the model, and a
  platform file states typed terms, not a record.
- **The shared `Diagnostic` is rlm's existing `check::Diagnostic`.** Codes are prefixed `RLM-`, `NROS-` and
  `PL-`, and they arrive through rlm's three-stage rename with the kebab-case id canonical.
- **A gap is a premise of kind `Absent`** on a bound, rejected by default; there is no new budget level.
- **Two disciplines inside a level:** `RankOrder` (ours) and `Unordered` (an rclcpp single-threaded executor).
- **Sign-off.** Each realizer's maintainer reviews, and a sign-off counts only once the user approves it in
  that realizer's session.

D13 and D14's shared resources and scheduler clusters are the note's section 11 (questions 7 to 9), signed off
with the rest: a resource carries a named protocol and a plain Linux `std::mutex` is `None`; a lock a realizer
cannot see is one `Absent` premise per verdict; a cluster names its policy, and a multi-core cluster or an
arbitrary affinity is unanalysable until a sound analysis for it exists.

### D13 — Shared resources, each with a named protocol

A callback's blocking has more causes than its level. Today the design knows two, and treats them apart:

- the level's worker (one started, less urgent member: preemption thresholds);
- the executor lock (assumed held per callback: P-lock).

Locks inside the RMW libraries (#6303), the Option A ceiling for exclusive groups (RFC-0150 §9.16), and any
resource shared across cores have no place to go.

DIR therefore holds **resources**. A resource is anything two callbacks cannot use at once: a mutually exclusive
group, an RMW session or buffer mutex, a driver, a shared data structure. Each resource records:

- the callbacks that take it, with the longest time each holds it;
- the cores those callbacks run on;
- its **protocol**, one of:

| Protocol | Where it applies | Blocking it gives |
| --- | --- | --- |
| `SameLevel` | every user is on one level of one core (today's S2.R12) | none beyond the level's own |
| `Ceiling` (stack resource policy, Baker 1991) | users on several levels of one core (Option A) | at most one critical section of a less urgent user whose ceiling is at or above the level |
| `MrsP` (Burns and Wellings 2013) | users on several cores | spin bounded by the number of contending cores times the section, charged as extra C; preserves single-core RTA |
| `Inheritance` | a third-party lock we cannot change (an RMW mutex using priority inheritance) | the chain of nested sections, or unanalysable when nesting is unbounded |
| `None` | a lock with no protocol | **no bound**: the verdicts that depend on it are unanalysable, an error on a safety image |

The blocking pass computes one term per resource with that protocol's analysis. The DIR validator checks that
each protocol's premise holds: `SameLevel` users really share a level, and a `Ceiling` resource stays on one core.

RTEMS implements several of these in the kernel. MrsP gives each lock a ceiling per scheduler instance and lets a
waiting task do the lock holder's work; MPCP, DPCP and FMLP variants were added for comparison (Shi, Chen et
al. 2021). It is the reference implementation to check our arithmetic against. Our kernels mostly do not offer
these protocols, so a protocol other than `SameLevel` and `Inheritance` is implemented by the executor
(Option A's system ceiling), and is adopted only when a worked example needs it (Q7).

**What a resource is not.** Scheduling theory separates three things that all delay a callback, and D13 holds
only the first:

| Primitive | What it is | Charged | Here |
| --- | --- | --- | --- |
| Shared resource (critical sections under a protocol) | a lock or exclusive object | blocking, bounded by the protocol | D13: groups, the executor lock, RMW and driver mutexes, data shared across cores |
| Non-preemptive region | code some work cannot preempt | blocking, at most one region | the level worker's run-to-completion (preemption thresholds; Wang and Saksena show a threshold is an SRP pseudo-resource) |
| Interference | work that preempts | on every release in the window | transport tasks (D18), interrupts and kernel overheads (D8, D9) |

**Wakes are interference with a named source** (the user's direction of 2026-12-16, RFC-0150 P-wake). A level
wakes only for a member's release or for a named periodic source with a stated period: the transport's polling
and keepalive, a monitor's check, a timer a component declares. Each source keeps its own period and is
counted at that rate; none is merged into a level rate, and there is no anonymous idle cadence. A component's
tick runs only after its own callbacks, so it is charged at their rate, as its own term. A component with a tick
and nothing that can run one of its callbacks is refused (at registration, and at build time where the model
shows it). A wake whose source
has no name and no stated rate (#6832) refuses the pass-overhead term until the runner states P-wake.

A queue's depth is none of these: it bounds a backlog, and decides loss (RFC-0150 §6).

### D14 — Scheduler clusters

A **cluster** is a set of cores scheduled by one scheduler instance with one policy, as in RTEMS's clustered
scheduling, where each cluster has exactly one scheduler instance. DIR places every level in exactly one cluster.

- **Partitioned** scheduling, today's only form, is clusters of one core. Its analysis is the per-core RTA.
- **A cluster of several cores** is analysed only where a sound analysis exists for its policy (global fixed
  priority with a known interference bound). Otherwise its verdicts are unanalysable, with the cluster named.
  They are never silently treated as partitioned.
- **A resource used from two clusters** needs a cross-cluster protocol (`MrsP`), or it has no bound.

The target fact record states which cluster shapes the kernel can realize: Zephyr's CPU masks, FreeRTOS SMP's
core affinity, or none. L3-to-L4 lowering refuses a cluster the kernel cannot pin. This replaces "one core per
call" in the joint note with a structure that also covers the multicore boards (#6307) and RFC-0150 S2.R13.

### D15 — The analysable profile

Every analysis rests on premises: the dispatch is the one modelled, a lock is held for one callback, nothing
blocks inside a callback, nothing is created after start. Today these are sentences in module docs (P-group,
P-lock) or scattered refusals (`blocking_calls`).

Ada's Ravenscar profile solves the same problem for tasking. It is a named subset chosen so that analysis applies
(FIFO within priorities, ceiling locking, no dynamic tasks), enforced by the compiler through a set of declared
restrictions.

The analysable profile is that, as a lint group, `nros::analysable`:

| Restriction | Premise it protects |
| --- | --- |
| no mutually exclusive group split across levels without a protocol | P-group (D13) |
| the executor lock held per callback, never per pass | P-lock |
| no multi-threaded executor in an analysed image | the dispatch model |
| no blocking call inside a callback, unless it is a declared suspension (#6302) | no hidden self-suspension |
| no entity, timer or subscription created after start | a finite, declared task set |
| no resource with protocol `None` | bounded blocking (D13) |
| every interrupt source stated (#6301) | complete interference |
| each sched task on its own executor: no node whose callback groups span tasks (#7061) | the per-task priorities |

A safety image denies the group. Other images warn (Q8). One assumption is excepted until #6819 lands: Q8's
ruling of 2026-12-16 lets a safety image build with "no timer or guard condition is created after the first spin"
written into its evidence as unchecked. The diagnostic names the restriction broken and the
analysis it invalidates, instead of a bare "unanalysable".

**As built (#6327 M2-4).** `nros_diagnostic_codes::ANALYSABLE` holds the group. The four restrictions the analysis
sees are its member lints, each its own code: `rt-profile-interrupts` (an unstated interrupt source),
`rt-profile-suspension` (a path that states no `suspension`, or a pass tail the analysis refuses),
`rt-profile-lock-protocol` (a shared lock with no protocol) and `rt-profile-pass-lock` (the executor's lock across a
pass tail). They were `rt-premise` gaps before. Two restrictions hold by construction and are stated with what
enforces them: a callback group binds one sched task, and no surface offers a multi-threaded executor. The one the
build cannot see, an entity created after start, is listed with #6819. A `[lints] "nros::analysable"` row sets every
member, and a member's own row outranks it. Two members were added since: `rt-profile-reaction` (a fault reaction
whose hop is not bounded, #7291) and `rt-profile-split-node` (#7061). The second is a node whose callback groups
span sched tasks: the C, C++ and mixed entries run such a plan on one executor, so no task preempts another, and
the per-task priorities the analysis assumes are not the ones the image runs (RFC-0047, the user's ruling of
2026-12-18). An image that denies the group stops on it, a safety image stops whatever its `[lints]` say, and any
other image warns.

### D16 — Modes

The steady-state analysis holds for one configuration of the system. Real systems have modes: lifecycle states,
the fallback levels of a hazard's sequence (rlm's fallback-level derivation), and a degraded mode after a fault.
ESA's TASTE generates one schedulability model per modal configuration and checks each.

Here an image's modes are listed in L1. L2 is lowered once per mode, with the callbacks active in that mode, and
L3/L4 per mode on the same target, so each mode has its own verdicts. Each transition has a pass of its own: the
mode-change horizon. During the switch, old-mode work still in flight interferes with new-mode work. The pass
bounds the time after which the new mode's steady-state verdicts hold (the start-up horizon is the transition
from boot; #6309).

A verdict is reported per mode, and a requirement holds for an image only if it holds in every mode that
requirement applies to.

### D17 — Rules are specification items with generated validation tests

A rule (an RFC-0150 S-rule, a pass in D8, a restriction in D15) is a **specification item** with:
- an id;
- its statement;
- the diagnostic code it can raise;
- a **validation test** that exercises it.

That test is a minimal system for which the rule must fire, and one for which it must not. The traceability
table (rule, code, test, RFC section) is generated, never written by hand.

This follows RTEMS's qualification for ESA. Its specification is a set of items with validation tests generated
from them, over 50,000 atomic requirements, and an item with no test, or a test with no item, is a finding.

For us it does two things:
- `nros code show <code>` can show the rule's minimal example;
- a missing test is caught by a gate, not by a reviewer.

It also gives the assurance plan (S8) its evidence trail: each verdict names the rules it used, and each rule
names its test.

### D18 — The RMW's own work, in either threading mode

The middleware is the largest gap a whole-system view finds in ROS: internal threads and locks, queues, and no
stated delay. nano-ros controls its RMW's threading, so both modes are kept and both are made analysable.

- **Executor-polled** (`Z_FEATURE_MULTI_THREAD=0`, today's bare metal). The read path, the lease and the
  keep-alive run as an `io` pseudo-callback of the executor, with a stated cost. No RMW lock is contended across
  priorities, and two task stacks are saved. The costs: a message waits for the next pass of that level, the
  session's lease depends on spins arriving often enough, and without a readiness form the executor polls rather
  than blocks.
- **Task-driven** (`zpico_exec` and `zpico_flush`, today's RTOS ports). It is analysable when four facts are
  stated:
  1. the tasks are servers in the transport band, released by the lease and keep-alive periods and by
     message arrivals bounded by S3's arrival curves;
  2. a measured cost per message;
  3. every RMW mutex is a D13 resource with protocol `Inheritance`, created as an inheritance mutex by the
     platform port (POSIX needs `PTHREAD_PRIO_INHERIT`);
  4. bounded critical sections: no socket I/O under a lock an application callback also takes.

  A backend states facts 3 and 4 as `[[rmw.facts.locks]]` rows in its `nros-rmw.toml`: each lock's
  protocol, whether a holder writes to a socket under it (`io`), the evidence for its hold times, and its
  holders, a class of callbacks or a backend task by name. The road hands them to the analysis through
  the image facts (#6456). Zenoh states its locks so: the tx lock is `io` in every tx mode today, so its
  holders' verdicts are Unanalysable (`rmw-lock-io`) until no path writes under it (#6679), and the
  other locks carry hold times measured on a host, at `declared` evidence until a target measures them.
  A backend that runs no task of its own, or holds no lock a callback takes, states the empty set in
  `[rmw.facts]` (`tasks = []`, `locks = []`). Leaving the key out still means unstated, a gap on every
  verdict (#6765).

  Fact 2's cost depends on the target, so it follows D9: the backend's `nros-rmw.toml` states the
  structure (which tasks, which parts, and when each is released) with host-measured costs at `declared`
  evidence, and a board states what it measured for the parts it ran, in the timing profile the image
  selects (#6761):

  ```toml
  [[timing.profiles.an385.rmw.zenoh.tasks]]
  name = "zpico_exec"
  evidence = "measured"
  work = [{ name = "message", c_us = 35 }]
  ```

  A row replaces the cost of the parts it names, their suspension when stated, and their evidence; a part
  it leaves out keeps the backend's. A row never states a release or a period, which are the backend's
  structure, and a task or part the backend does not state stops the build. A `measured` row holds only
  under the profile's run record (`source = "measured"`, a `run`, and the `conditions` of a run on the
  board), by the same predicate as every measured term of D9, so a profile without one is refused, and a
  verdict that charges it names that run. A task's evidence is the weakest over EVERY part it
  charges, a part the board states and one it leaves to the backend alike, so measuring the message path
  alone leaves a task with a host-measured keep-alive at `declared`. When the weakest evidence of a
  verdict comes from a backend task, the `execution-time-evidence` gap names the task and part, and points
  at this table.

  Fact 4 is a board fact too when the lock is held across a socket write: whether the write waits depends
  on the target's network stack. A board states it beside the task costs (#6767):

  ```toml
  [timing.profiles.an385.rmw.zenoh.write]
  blocks = false
  full_buffer = "deferred"   # or "dropped"
  c_us = 40
  evidence = "measured"
  deferral_us = 500          # deferred only: how soon the link drains the buffer
  queue = 4                  # deferred only: how many writes wait
  retry_holder = "zpico_flush"  # deferred only: the backend task that sends them
  ```

  Stated in full, each holder's section on the lock is at least `c_us` (a section stated longer keeps its
  length) and its holders lose `rmw-lock-io` (RFC-0150 S7.R1-lock). `retry_holder` names a task: a retry
  no task sends has no bounded send time.
  Anything less keeps the refusal. A `dropped` write is a transport loss, so every route through a hop the
  image writes goes through S7.R9's clause; with no transport-loss bound stated yet, such a route is
  refused. A `deferred` write delays the message by `deferral_us` plus the retry holder's response, which
  widens the next hop's jitter (only where this image writes the hop), adds a term to the route, and must
  fit the session's queue: every write the image makes counts, one per (path, topic), each over the
  closed window [0, residence], and so does every part of the backend's tasks, since no fact says which
  parts send: a periodic one (a lease, a keep-alive) once per period, a per-message one (zenoh-pico answers
  a PUT request with a final response) once per message of each message-driven callback, and one released
  by nothing stated refuses the queue. The retry
  holder's C grows by `queue` × `c_us`, not one `c_us`: one of its jobs can drain the whole queue, and each
  send it makes is its own cost. On the lock it is one more section of `c_us`, because blocking is charged
  by a section's length, not by how many sections there are. `deferral_us`
  is a claim about the network that no measurement on the node can back, so every report lists it as an
  assumption (`rt-link-assumption`, NROS-0046), and a safety image stops until it accepts it with
  `[lints] rt-link-assumption = "warn"`.

Which mode a board class should use is measured, not assumed: latency, throughput, CPU, RAM and the callback
length that starves the lease, in both modes on one board (#6456). The descriptor already states each mode's
receive stage (`[rmw.realtime.rx]`, `drive = "executor-polled"` or `drive = "task"`), so the analysis reads the
mode as a realization fact. Related work: Kronauer et al. 2021 measured that the hand-off from the middleware to
the client library dominates small-message latency, and the Sant'Anna analysis of DDS models a middleware as
chains of internal threads, which is the task-driven case.

### D19 — An action is five endpoints and the author's own work

A ROS 2 action is three services and two topics:

| Part | Kind | Release (server side) |
| --- | --- | --- |
| `send_goal` | service | sporadic: the action's goal `min_interarrival` |
| `cancel_goal` | service | sporadic: its own key, else the goal's |
| `get_result` | service | inherited: one request per accepted goal |
| `feedback` | topic, published | an output of whichever callback publishes it |
| `status` | topic, published, transient local | an output of whichever callback changes a goal's state |

The goal's execution is not an action callback. The author runs it in their own callbacks, typically a timer
that steps each active goal, publishes feedback and completes the goal. Those callbacks are analysed like any
other. The result's response is sent from the callback that completes the goal, so its delay is that callback's
response time.

So an action needs no new analysis, only release keys: a goal `min_interarrival` (or `max_rate`), an optional
cancel rate, and a bound on a goal's duration for the end-to-end chain send_goal → steps → result. That is a
grammar proposal to ros-launch-manifest (Q9). The client side mirrors it: the goal and result responses inherit
their requests' spacing, and the feedback subscription takes the server's feedback rate. Until the keys exist an
action is unanalysable (#6069), as today.

### D20 — The other gaps ROS leaves, and their direction

| Gap in ROS | Direction | Tracked |
| --- | --- | --- |
| 1. No timing facts in the API (arrival, execution time, response deadline; QoS `deadline` is a liveness check) | the contract states them; each execution time carries its evidence level, and a safety verdict needs a strong one | #6457 |
| 2. Endpoints created at run time | the declared inventory, checked at build time and enforced at run time; D15 is the analysable profile | RFC-0150 §9.18 |
| 3. An executor without real-time semantics | our own executor (levels, run to completion); the starvation counterexample against multi-threaded executors (Teper et al., EMSOFT 2024) as a regression test; Option A's ceiling when an example needs it | #6459 |
| 4. The middleware is a black box | D18 | #6456, #6303 |
| 5. No end-to-end concept | rlm composes chains; maximum reaction time equals maximum data age (Günzel et al. 2023), so a chain has one number; logical execution time (Option B) for deterministic chains | rlm |
| 6. Services and actions have no timing model | services as sporadic requests with inherited responses; actions by D19; a synchronous call in a callback is a self-suspension (Chen et al. 2019), charged suspension-obliviously or refused in the profile | #6069, #6302 |
| 7. No overload handling | budgets (sporadic server; NuttX `SCHED_SPORADIC`), mixed criticality (Option C), modes (D16, Real and Crespo 2004), and weakly-hard deadlines | #6458, #6309 |
| 8. No placement or memory determinism | placement derived (S2.R13), memory sized from the declarations; interference between cores through shared hardware (bandwidth regulation, MemGuard) on Cortex-A and R boards | #6306, #6307 |
| 9. No time base across devices | Günzel's compositional analysis bounds a chain without synchronised clocks, as the default; a stated gPTP bound ε per crossing as the tighter option | #6308 |

## Relationship to other RFCs

- **RFC-0150** keeps the rules: what each step computes and why it is sound. This RFC is the structure that
  runs them. Where the two describe one artifact, RFC-0150 owns its meaning and this RFC owns its type, its
  level and its validator. The gaps in D8 become RFC-0150 rules, added there with their soundness argument.
- **RFC-0154** places the chain analyses on these levels: merge semantics, routes, arrivals and chain
  composition on L2 (rlm), coupling between chains and reservations on L3, the per-step facts from L4. It also
  states the arrivals/response-times loop (its D7), which runs as one pass on RIR as "Fixed points are passes
  too" says, with D7's iteration and bound as its body.
- **RFC-0129** owns diagnostic codes, `nros explain` and the location of a refusal. This RFC amends it with
  lint levels (D4), with origins for derived nodes (D5), and by extending the located surface from
  `system.toml` to contracts.
- **RFC-0050** owns the SystemModel, which is L1.
- **RFC-0142** owns the run-time trace and its Perfetto format; D10's predicted timeline uses the same tracks
  so the two compare in one viewer, and `nros rt compare` reads its converted traces.
- **RFC-0078** owns execution-time evidence; observations from `nros rt compare` feed it and never replace a
  bound.
- **RFC-0150's Options A and C** become instances of D13 (a `Ceiling` resource) and D16 (a high-criticality
  mode); their triggers stay as RFC-0150 states them.
- **RFC-0032** and **RFC-0068** own the code generators, which consume L5's inputs and are unchanged.

## Roadmap

Six milestones, each usable on its own. The work items are sub-issues of the tracking issue (#6300); the
missing analyses are #6301 to #6311.

| Milestone | Delivers | Acceptance |
| --- | --- | --- |
| **M0 — Ruling** | the direction (approved 2026-12-11) and the answers to Q1 to Q6 | recorded in this RFC |
| **M1 — One driver, one voice** | the driver (D6); coded diagnostics with lint levels (D4); origins for `system.toml` and key paths for contracts (D5) | the three roads only render; one finding is a warning on a plain image and an error on a safety image; no uncoded refusal reaches a user |
| **M2 — Readable levels** | TIR, DIR and RIR as types with validators (D1, D2), with resources (D13) and clusters (D14) in DIR; `--emit` (D7); the analysable profile as a lint group (D15); the response-time table, priority map and utilisation views in text, JSON and the first HTML report (D10) | the views exist for every in-tree image, and two builds of one image diff cleanly |
| **M3 — Passes, and RTA in the build** | the derivation split into lowerings and passes (D3); `rta` and the S3/S7 fixed point running on RIR; the target fact record with decomposed overheads and the in-tree timing suite (D9); the executor's per-callback counters (D10); `nros rt why`; the worst-case timeline in Perfetto | every in-tree image has a verdict per callback; the timeline opens in Perfetto beside an RFC-0142 trace |
| **M4 — The unsafe gaps closed** | interrupts (#6301), self-suspension (#6302), RMW locks as D13 resources (#6303), queue backlog (#6304), with the arrival-curve view | each pass has its RFC-0150 rule, a regression test that fails without it, and its diagnostic |
| **M5 — Chains and loss** | S7.R6 to S7.R9: chain latency, data age, reaction time and (m, K); the chain waterfall; `nros rt compare` against traces | an end-to-end requirement in an in-tree contract is met or refused with its terms; an observation above a bound is an error |
| **M6 — The rest, and the ecosystem** | tick (#6305), CRPD (#6306), core interference and multi-core clusters (#6307, D14), clock offset (#6308), start-up and mode horizons with per-mode analysis (#6309, D16), sensitivity (#6310), FTTI with realized latencies (#6311); the sensitivity view; AMALTHEA, Cheddar, MAST and DOT export; the specification items and generated traceability (D17); the editor (D11, split out to #7566 on 2026-12-23: M6 closes without it) | every row of D8 is a pass or says why not; an exported AMALTHEA model of an in-tree image validates against the AMALTHEA schema of the pinned APP4MC version (a manual load in APP4MC is recorded on #6330 when someone with APP4MC does it) |

M1 and M2 change no verdict and can start as soon as M0 is ruled. M4 is the milestone that makes a `Meets`
trustworthy on a networked board. The views arrive with the passes they show, not afterwards, so every
analysis is reviewable from the day it lands.

## Migration

No big-bang. The derivation keeps working at every step:

1. The driver (D6) wraps the present `derive` call, so the three roads call one function and render one
   result. Behaviour is unchanged, and a later change to severity happens in one place.
2. The diagnostics move to `Diagnostic` with codes, one family at a time (refusals, degradations, agreement
   errors), with lint levels (D4).
3. The levels become explicit types with validators, by wrapping RFC-0150's existing artifacts, and `--emit`
   (D7) comes with them.
4. The monolithic derivation is split into lowerings and passes, one step of RFC-0150 at a time, each move
   checked by the existing tests producing the same artifacts.
5. Each analysis in D8 marked as a gap is added as a pass, with its RFC-0150 rule, its tests and its
   diagnostic.

## Design rationale: each choice against its alternatives

Each entry gives the choice, the alternatives it was weighed against, the argument, and the cost accepted. The
entries follow the D-sections. RFC-0150 section 9 argues the scheduling model itself (path ranking, groups,
preemption thresholds); these entries argue how the compiler is organised around it.

### R1 — A compiler with explicit levels (D1)

**Alternatives.**
- (a) Keep one derivation function and factor helpers out of it.
- (b) A rule engine (Datalog, or an SMT model) over one flat fact base.
- (c) Export the system to an existing analyser (Cheddar, MAST, SymTA/S) and read back its verdicts.

**Argument.**
- *Against (a).* Helpers do not stop a new analysis reaching into the middle of the derivation and depending on
  its order. That is the present state: about 1,900 lines whose order is the design. Levels give a pass a typed
  input it cannot see past.
- *Against (b).* A rule engine is good at agreement checks (L1), but response-time analysis is a fixed point
  over arithmetic, and network calculus is min-plus algebra. Neither is natural in Datalog. An SMT encoding of
  RTA exists in research but gives no `nros rt why` an engineer can read.
- *Against (c).* An external analyser cannot see our facts: the executor's levels, the cooperative server's
  carried-in job, the RMW's components. It cannot produce our diagnostics with origins, and it would put a
  non-Rust tool in the build. We keep (c) as an **export** for independent checking (D10), not as the
  analysis.

**Cost accepted.** The lowerings are code we own and must keep correct. That is why each level has a validator
(D2).

### R2 — Five levels, split at timing, dispatch and realization (D1)

**Alternatives.**
- (a) Three levels: model, schedule, artifacts.
- (b) One level per RFC-0150 step (eight).

**Argument.**
- The split points are where a new kind of fact enters: timing semantics, then the dispatch decision, then the
  target. Each is also where an analysis first becomes possible: queue backlog at L2, blocking at L3, RTA at L4.
- *Against (a):* a merged "schedule" level makes the target-independent checks wait for a target, and that loses
  the property that L2 findings are the same for every board.
- *Against (b):* several steps add no new kind of fact (S4 and S5 both decide dispatch). A level per step would
  give passes eight types to choose from and no rule for which.
- The split also matches the repository boundary (D12): L2 is the last runtime-free level, so it is the last
  shared one.

**Cost accepted.** Two analyses straddle a boundary. RTA reads DIR's levels and RIR's overheads, so it sits at
the lower level and reads the upper one through RIR.

### R3 — Passes read; only lowerings write (D3)

**Alternatives.**
- (a) LLVM-style transform passes that rewrite the IR.
- (b) Analyses embedded in the lowerings.

**Argument.** A pass that mutates the IR makes every later pass depend on its side effects and on the order of
execution, which is the coupling the design exists to remove. Analyses embedded in lowerings (b) cannot run
when lowering stops, so a user would see one error per build. Read-only passes over an immutable level can
all run, in any order their `needs` allow, and a new one is one file.

**Cost accepted.** A transformation that is genuinely needed, such as merging bands, must be a lowering decision,
not a pass. That is right: it changes what the image is.

### R4 — Errors stop lowering, not analysis (D3)

**Alternatives.**
- (a) Stop at the first error.
- (b) Continue lowering through errors.

**Argument.** (a) gives one finding per build, which turns a review into many rebuilds. (b) builds levels from
inputs known to be wrong, so the findings below an error are artefacts of the error. rustc chose the middle
course for the same reasons: every check at a level runs, and lowering stops at the first level with an error.

**Cost accepted.** An error at L2 hides L4 findings until it is fixed. They could not be trusted anyway.

### R5 — Severity is a lint level (D4)

**Alternatives.**
- (a) Each pass chooses (today).
- (b) One global strict flag.
- (c) Every finding an error.

**Argument.**
- (a) is how "would refuse this build" happened: the same fact had different severities on different roads.
- (b) cannot express "unanalysable is acceptable on this demo, but a missed hard deadline never is".
- (c) makes every demo unbuildable until every fact is stated, which pushes users to delete contracts rather
  than state them.

Lint levels with a profile-driven default are rustc's and Cargo's answer, already understood by our users.
Hard errors stay outside the lint system, so no table can lower a soundness error.

**Cost accepted.** A user can `allow` a lint and ship an unanalysed image. The integrity profile is what
forbids it where it matters, and a safety image's lint table is reported in its assurance plan.

### R6 — Origins as key paths, resolved when printed (D5)

**Alternatives.**
- (a) Byte spans carried in every IR node.
- (b) No locations: identifiers only (today).

**Argument.** Spans would need every parser and every serde structure to carry them. The SystemModel crosses a
process boundary (the resolver), and spans in it would bind the model format to file offsets. Key paths are
already what our files are addressed by, and RFC-0129 D7 resolves them to lines on the error path only. (b) is
the present complaint.

**Cost accepted.** A key path can name a line the user did not write, such as a launch-file substitution. The
note chain shows the step that produced it.

### R7 — One driver for every road (D6)

**Alternatives.** (a) Each road calls the passes it needs (today: three call sites).

**Argument.** Making one refusal stop the build took the same change in three places (#6264). A road that
calls passes itself can skip one, and nothing tells it that it has.

**Cost accepted.** The proc macro, the CLI and CMake all wait for the whole compilation. It takes milliseconds.

### R8 — Readable text emission, versioned JSON beside it (D7, D10)

**Alternatives.**
- (a) JSON only.
- (b) No emission: views only.

**Argument.** A reviewer reads diffs, and JSON diffs poorly. Tools need a schema, and text has none. Each
format serves one reader. (b) leaves the levels as invisible as they are today.

**Cost accepted.** Two formats to keep. The text is declared unstable across releases, so it is the cheaper of
the two.

### R9 — Response-time analysis at L4 (D8)

**Alternatives.** At L3, with platform terms added afterwards.

**Argument.** The tick, interrupts and the decomposed overheads (D9) enter inside the fixed point; they are not
additions to its result. An RTA at L3 would be a different, optimistic number that no one should read.

**Cost accepted.** A target is needed before any response time exists. L2's checks are the early answer.

### R10 — Target facts as a measured, versioned record (D9, Q5)

**Alternatives.**
- (a) Extend the board descriptor.
- (b) One overhead number per board (today).
- (c) Hard-coded per-kernel defaults.

**Argument.**
- A board descriptor states what the hardware is. Timing facts are what was measured on it, under a load, with
  a build, and they change when the kernel or the configuration changes. RFC-0078 already keys execution times
  on a named profile, and these facts belong beside them.
- (b) cannot be checked against a measurement or attributed to a mechanism (D9).
- (c) is a fact nobody measured, presented as one somebody did. A default that is wrong for the board is worse
  than an absent fact, which is at least reported.

**Cost accepted.** A board without a profile has unanalysable verdicts until the timing suite runs on it.

### R11 — Views are rendered pass results, not a viewer's own analysis (D10)

**Alternatives.** (a) A visualisation tool that recomputes what it shows.

**Argument.** A second computation is a second answer, and the two will disagree. A view drawn from the pass
results cannot. Perfetto is reused for the predicted timeline because RFC-0142 already uses it for the recorded
one, so prediction and observation compare in one viewer.

**Cost accepted.** A view can only show what a pass computed. A pass is added first.

### R12 — Shared resources with named protocols (D13)

**Alternatives.**
- (a) Keep the group-on-one-level rule as the only mechanism and treat every lock as P-lock.
- (b) Priority inheritance everywhere.
- (c) Forbid locks in callbacks.

**Argument.**
- (a) has no answer for RMW locks taken at several levels (#6303), or for a resource shared across cores.
  Those are present today, and unmodelled.
- (b) bounds blocking only for unnested sections and still lets chains of blocking form. Its analysis is
  weaker than a ceiling's on one core, and on several cores it does not preserve single-core RTA, which MrsP
  was designed to do.
- (c) is unenforceable for third-party libraries, which take locks we did not write.

Naming the protocol per resource lets each get the strongest analysis it qualifies for, and makes `None` a
visible finding.

**Cost accepted.** A `Ceiling` or `MrsP` resource needs executor support that our kernels do not provide. It is
built only when a worked example needs it (Q7).

### R13 — Scheduler clusters (D14)

**Alternatives.**
- (a) Partitioned only (today).
- (b) Global scheduling across all cores.

**Argument.** Clusters contain both alternatives: partitioned is clusters of one core, and global is one
cluster of all of them. The choice per image is then a configuration, not a redesign. (a) cannot describe the
multicore boards already in tree. (b) has weaker analyses, and our executor's levels are per-core workers.

**Cost accepted.** Clusters larger than one core are unanalysable until a sound analysis for their policy is
added, and they say so.

### R14 — The analysable profile as a lint group (D15)

**Alternatives.**
- (a) Premises as documentation (today).
- (b) Hard refusals.
- (c) A separate "safe" API surface.

**Argument.**
- (a) is how P-lock lived in a module doc until a review asked who checks it.
- (b) blocks prototypes that do not need a bound.
- (c) doubles the API, and Ravenscar shows a profile over one language works.

A lint group gives one name to deny on safety images. A diagnostic can then say which premise broke, which is
the "why unanalysable" users ask for.

**Cost accepted.** Some restrictions are checked conservatively (a blocking call is detected by name), and can
flag code that is in fact bounded. A declared suspension (#6302) is the way out.

### R15 — Per-mode analysis with transitions (D16)

**Alternatives.**
- (a) Analyse the union of all modes as one task set.
- (b) Steady state only (today).

**Argument.** (a) is sound but charges every mode with every other mode's work. A degraded mode that sheds
load gets no credit for shedding it, so the analysis refuses designs that are correct. (b) ignores the
transient where faults actually happen. Per-mode analysis is what TASTE does, and it is what an FTTI argument
needs: the reaction runs in the new mode.

**Cost accepted.** Analysis time grows with the number of modes. The transition analysis is pessimistic until
a protocol for mode changes (for example, a quiescent point) is stated.

### R16 — Counters as well as traces (D10)

**Alternatives.** (a) Traces only.

**Argument.** A trace needs a buffer and a host to drain it. Many target images have neither in deployment.
RTEMS's rate monotonic manager shows that a handful of counters per periodic task is enough to report misses
and observed extremes, and costs almost nothing.

**Cost accepted.** Counters give extremes, not the schedule that produced them. A miss found by a counter is
diagnosed with a trace.

### R17 — Specification items with generated tests (D17)

**Alternatives.**
- (a) Tests written by hand beside the code.
- (b) Prose rules in the RFC only.

**Argument.** (a) gives no way to see that a rule has no test, and no way to show a qualification reviewer the
mapping. (b) is RFC-0150 today: precise, but nothing ties a rule to evidence. RTEMS's qualification shows that
generating tests from specification items scales to tens of thousands of requirements and makes the gaps
mechanical to find.

**Cost accepted.** A rule change edits a specification item as well as code. The gate makes that visible
rather than optional.

### R18 — A hand-written pass manager (D3, Q2)

**Alternatives.** (a) A query system (`salsa`) with memoisation.

**Argument.** The compilation takes milliseconds and has tens of passes. A query system's benefit is
incremental reuse, which only an editor (D11) needs. Adopting it now would shape every pass around a framework
before we know the passes.

**Cost accepted.** If the editor arrives, the pass manager may be replaced. Passes are plain functions over a
level, so the move is mechanical.

### Where the argument is weakest

- **Measured overheads are conditional.** An overhead measured under one load holds under that load
  (Brandenburg's caveat for LITMUS^RT). The profile records the conditions, but nothing proves that the
  deployment's load is no worse. This is a premise of every verdict that uses a measured term, and the
  assurance plan states it.
- **The level boundaries may leak.** RTA already reads two levels, and a future analysis may need a fact from
  L3 at L2. If that recurs, the split points are wrong, and R2 should be revisited rather than worked around.
- **Protocols our kernels lack.** D13's `Ceiling` and `MrsP` exist as kernel features on RTEMS, not on Zephyr or
  FreeRTOS. Implementing them in the executor needs a proof that they compose with the level workers.
- **The analysable profile can be too strict.** A restriction checked by name can refuse bounded code. The
  escape (a declared suspension, a stated bound) must stay cheap, or users will `allow` the group instead.
- **The evaluation has not run.** The skeleton, soundness and usability evaluations (tracked by #6344) exist to
  test exactly these points before implementation starts.

## Rulings

The user ruled every open question: Q1 and Q9 in this RFC's session, Q2 to Q8 in the manager session, which
relayed them. All follow the recommendation, except Q8, which the user widened.

- **Q1: where the compiler lives.** Ruled 2026-12-11 with D12: four crates under `packages/tooling/`.
- **Q2: the pass manager.** (a) Hand-written, as in D3 (2026-12-12). A query system is revisited only if an
  editor integration needs incremental results.
- **Q3: an unanalysable callback on an image that supervises nothing.** (a) `warn` (2026-12-12).
- **Q4: contract origins.** Yes (2026-12-12): nano-ros proposes to ros-launch-manifest that the resolved
  SystemModel keep each contract entry's file and key path, so a diagnostic can point at the line (issue 14
  there).
- **Q5: the target fact record.** (b) A separate per-board timing profile beside the WCET profile (2026-12-12):
  the interrupt, cache, core-sharing and clock facts are measured and versioned like execution times.
- **Q6: the visualisation surface.** (a) Static files only (2026-12-12): the HTML report, Perfetto, DOT,
  AMALTHEA and JSON. **Amended 2026-12-25 (the user, #7732):** a local, read-only live viewer is also allowed,
  built as a new nano-ros viewer that reuses play_launch's vendored web stack (D10, "The live design
  viewer"). The static files stay the artifact a pull request carries.
- **Q7: which resource protocols the executor implements, and when.** (a) All five are modelled now (2026-12-12).
  `Ceiling` and `MrsP` are implemented in the executor only when a worked example needs one.
- **Q8: the level of the analysable profile, and what a safety image denies.** (a) `deny` on safety images,
  `warn` elsewhere (2026-12-12), and wider than the profile. A safety image (one whose contract supervises a
  deadline) also denies `rt-premise` (a bound rests on a fact nobody stated) and `rt-realization` (the board
  does not realize what the analysis assumed), beside `rt-unbounded-release` and `rt-deadline-infeasible`. The
  image stops on unchecked assumptions and on mismatches between the build and the analysis. Accepted
  consequence: every bound carries premise gaps today, so every safety image stops until its premises are
  stated. Each refusal names the fact to state and where it goes, and how to accept it for one image
  (`[lints] <lint> = "warn"`) when it cannot be stated yet. `rt-level-merge` stays a warning, because a merge
  is analysed, not assumed.
  **Exception, the user's ruling of 2026-12-16 (relayed by the manager session, recorded on #6819).** One
  unchecked assumption does not stop a safety image: *no timer or guard condition is created after the first
  spin*. I(n) lists endpoints only, so nothing checks it yet, and no user can state it. Until #6819 extends
  I(n) to timers and guard conditions in C, C++ and Rust, a safety image builds with it, and:
  - its timing evidence names the assumption, "no timer or guard condition is created after the first spin
    (unchecked, #6819)", in the machine-readable record and in the human report, never only in a log;
  - the `nros::analysable` lint for "nothing created after start" reports it on a safety image as an
    unchecked assumption, not as a stop.

  The exception covers this one assumption and nothing else: every other unchecked assumption still stops a
  safety image. It ends when #6819 lands, when the assumption becomes a checked fact and this paragraph is
  removed. It must not outlive that issue.
- **Q9: action release keys.** Yes (2026-12-12): proposed to ros-launch-manifest as issue 13 there, with the
  placement left to rlm.

The joint design note with ros-launch-manifest and play_launch is signed off by both realizers on all nine of
its questions (D12).

## Questions for the ruling

All ruled; see [Rulings](#rulings). Kept as asked, with each ruling beside it.


- **Q1 — Where the compiler lives. Ruled 2026-12-11** (D12, points 8 and 9): four new crates under
  `packages/tooling/`, `nros-rt-ir`, `nros-rt-passes`, `nros-rt-driver` and `nros-rt-views`, with
  `nros-orchestration-ir` keeping the schema types until each analysis moves into `nros-rt-passes` or rlm.
- **Q2 — Pass manager.** (a) Hand-written, as in D3. (b) A query system (`salsa`) from the start. Recommended:
  (a), with (b) revisited only if an editor integration needs incremental results. **Ruled 2026-12-12: (a).**
- **Q3 — The default for an unanalysable callback on an image that supervises nothing.** (a) `warn`.
  (b) `allow`. Recommended: (a). It is today's behaviour, and it keeps the gap visible. **Ruled 2026-12-12: (a).**
- **Q4 — Contract origins.** Propose to ros-launch-manifest that the resolved SystemModel keep each contract
  entry's file and key path. Recommended: yes. Without it, contract diagnostics carry key paths but no line. **Ruled 2026-12-12: yes.**
- **Q5 — The target fact record.** (a) Extend the board descriptor (`nros-board.toml`) with the interrupt,
  cache, core-sharing and clock facts. (b) A separate per-board timing profile beside the WCET profile.
  Recommended: (b). These facts are measured and versioned like execution times, and RFC-0078 already keys
  measurements on a named profile. **Ruled 2026-12-12: (b).**
- **Q6 — The visualisation surface.** (a) Static files only: the HTML report, Perfetto, DOT, AMALTHEA, JSON.
  (b) Also a local interactive viewer (`nros rt serve`). Recommended: (a). Every view is a file a reviewer can
  attach to a pull request, Perfetto already gives an interactive timeline, and a server is one more thing to
  keep working; (b) can follow if the HTML report proves too static. **Ruled 2026-12-12: (a).** **Amended
  2026-12-25 (#7732): (a) plus a local read-only live viewer**, which the user asked for to see the system
  while editing it. Of three places for it (a design mode in play_launch's web UI, a new nano-ros viewer
  reusing play_launch's vendored stack, a frontend both share), the user chose the new nano-ros viewer.
- **Q7 — Which resource protocols the executor implements, and when** (D13). (a) Model all five now and implement
  `Ceiling` and `MrsP` in the executor only when a worked example needs one. (b) Implement `Ceiling` (Option A)
  now. Recommended: (a). `SameLevel` and `Inheritance` cover today's images, and `None` makes the rest visible.
  An executor protocol needs a composition proof, worth paying for only against a real miss. **Ruled 2026-12-12: (a).**
- **Q8 — The default level of the analysable profile** (D15). (a) `deny` on safety images, `warn` elsewhere.
  (b) `deny` everywhere. Recommended: (a). It matches Q3, and a prototype should build. **Ruled 2026-12-12:
  (a), and it reaches beyond the profile's own restrictions.** A safety image also denies `rt-premise` (a bound
  rests on a fact nobody stated) and `rt-realization` (the board does not realize what the analysis assumed),
  beside `rt-unbounded-release` and `rt-deadline-infeasible`: the image stops on unchecked assumptions and on
  mismatches between the build and the analysis. Accepted consequence: every bound carries premise gaps today, so
  every safety image stops until its premises are stated. Each refusal names the fact to state and where it goes,
  and says how to accept it for one image (`[lints] <lint> = "warn"`) when it cannot be stated yet.
  `rt-level-merge` stays a warning: a merge is analysed, not assumed.
- **Q9 — Action release keys** (D19). Propose to ros-launch-manifest a goal `min_interarrival` (or
  `max_rate`), an optional cancel rate and a goal-duration bound on an action endpoint. Recommended: yes. Without
  them every action stays unanalysable, and the user wants actions kept. **Ruled 2026-12-12: yes.**

## Design background

- rustc's levels, query system and MIR validation: the rustc dev guide, "Overview of the compiler" and "MIR".
- The ROS 2 timing analyses the chain rules must agree with: Casini et al., ECRTS 2019 (response time of
  processing chains); Teper et al., RTSS 2022 (reaction time and data age); the multi-threaded executor
  analysis, arXiv 2408.08440; and the survey by Casini, Chen, Li et al., arXiv 2601.10722.
- The TU Dortmund line on ROS 2 executors (Chen's group), the closest prior work to the level derivation and core
  placement: Teper, Betz, Günzel et al., RTAS 2024 (end-to-end analysis and optimisation of multi-executor
  systems; the baseline to evaluate placement against); Teper, Bell, Günzel, Gill and Chen, arXiv 2408.03696
  (an events executor that behaves as classical fixed-priority periodic tasks); Bell, Teper, Günzel, Gill and
  Chen, arXiv 2512.16926 (fixed-priority and EDF schedules for ROS 2 graphs on one processor; the starting point
  for EDF levels). All target Linux executors, so their models carry over and their scheduling results need
  adapting to a static RTOS executor.
- Cause-effect chains: Günzel, Teper, Chen, von der Brüggen and Chen, ECRTS 2023 (maximum reaction time equals
  maximum data age, so a chain has one end-to-end number); compositional analysis of unsynchronised distributed
  chains and probabilistic reaction time, both ACM TECS 22(4), 2023; and the tutorial on end-to-end latency of
  cause-effect chains by Günzel, Teper, von der Brüggen and Chen, 2024.
- Self-suspension: Chen, Nelissen et al., "Many Suspensions, Many Problems", Real-Time Systems 55(1), 2019, which
  documents that much of the published analysis of self-suspending tasks is flawed; a suspension analysis is
  adopted only where that review confirms it, and suspension-oblivious analysis is the default.
- The views: Cheddar (Singhoff et al.), MAST (Harbour et al.), SimSo (Chéramy et al.), SymTA/S, Inchron
  chronSUITE, Vector TA Tool Suite, Percepio Tracealyzer, Eclipse Trace Compass; network calculus tools RTC
  Toolbox and DiscoDNC; Eclipse APP4MC and its AMALTHEA model; the critical scaling factor, Lehoczky, Sha and
  Ding 1989.
- RTEMS: MrsP (Burns and Wellings, "A Schedulability Compatible Multiprocessor Resource Sharing Protocol",
  ECRTS 2013) and its RTEMS implementation; Shi, Chen et al., "Supporting Multiprocessor Resource
  Synchronization Protocols in RTEMS", arXiv 2104.06366 (MPCP, DPCP and FMLP in RTEMS); the dependency graph
  approach to multiprocessor synchronisation (Chen, von der Brüggen, Shi and Ueter, 2018), extended to periodic
  tasks and nested resources by Shi et al. (RTCSA 2021), an alternative to MrsP for D13; clustered scheduling and the rate monotonic manager
  (RTEMS Classic API Guide); the RTEMS SMP qualification data package for ESA (rtems-qual.io.esa.int).
- ESA's TASTE toolchain: AADL models, Ocarina code generation for RTEMS, and Cheddar and MAST schedulability
  analysis per modal configuration.
- The Ravenscar profile: ISO/IEC TR 24718, "Guide for the use of the Ada Ravenscar Profile in high integrity
  systems".
- Overhead-aware analysis: B. Brandenburg, "Scheduling and Locking in Multiprocessor Real-Time Operating
  Systems", PhD thesis, UNC 2011; LITMUS^RT and Feather-Trace; a survey of multiprocessor real-time locking
  protocols, arXiv 1909.09600.
- The stack resource policy: Baker, Real-Time Systems 3(1), 1991.
- Interference between cores: EASA AMC 20-193 and FAA AC 20-193 (January 2024), which replaced CAST-32A.
- Freedom from interference in time, and timing monitoring: ISO 26262; AUTOSAR Classic Platform, "Overview of
  Functional Safety Measures" (R24-11).

## Changelog

- 2026-12-25: Q6 amended on the user's ruling (#7732): a local read-only live design viewer is allowed beside
  the static files, built as a new nano-ros viewer reusing play_launch's vendored web stack. D10 gains "The
  live design viewer". Work tracked by #7733.

- 2026-12-24: D7 amended: the tir level records the sha256 of the model it was derived from (#7587).
- 2026-12-24: `nros rt compare` reads a row's `excluded_jobs` (above 0, that row's maxima are lower bounds only)
  and the document's `refused` list, printed with its reasons (#7073).
- 2026-12-24: D15 gains a ninth restriction, each sched task on its own executor, as the member lint
  `rt-profile-split-node` (#7061): the analysable profile stops on a node whose callback groups span sched tasks,
  as the user ruled on 2026-12-18. The "As built" paragraph also names `rt-profile-reaction` (#7291).
- 2026-12-16: interference names its wake sources (RFC-0150 P-wake), on the user's direction relayed by the
  manager session (#6820, #6832): no shared level rate, no idle cadence, the tick only after its own callbacks.
- 2026-12-16: Q8 gained one exception, on the user's ruling (relayed by the manager session, #6819): until
  #6819 lands, a safety image builds with the unchecked assumption that no timer or guard condition is
  created after the first spin, named in its evidence and reported by `nros::analysable`.
- 2026-12-14: the user ruled that an unstated start-up or mode-change horizon on a safety image is a premise
  gap that stops the build (#6610): D8's horizon row says so. D12 point 7: the view formats are incubated in
  `nros-rt-views`, then moved to rlm. D9 no longer speaks of one overhead per release, names the conditions
  record a measured profile carries, and points to RFC-0150 S7 for how each term is charged.
- 2026-12-12: every question ruled (Rulings section); status Accepted.
- 2026-12-12: D12 records the joint note signed off by both realizers (76a6cd5), section 11 included.
- 2026-12-12: Q8 ruled: a safety image denies `rt-premise` and `rt-realization` too; D4 lists the set.
- 2026-12-12: D13 now separates resources from non-preemptive regions and interference. Added D18 (the RMW in
  either threading mode, both kept and made analysable), D19 (an action as five endpoints plus the author's own
  work) and D20 (the other gaps ROS leaves), and Q9, on the user's direction of the same day.
- 2026-12-12: Design background gained the TU Dortmund work on ROS 2 executors, cause-effect chains and
  multiprocessor locking, on the user's direction to check it for relevance.
- 2026-12-11: drafted, from the user's direction of the same day. The user approved the direction the same day.
- 2026-12-11: folded in the related work around RTEMS (D13 resources with protocols, D14 clusters, D15 the
  analysable profile, D16 modes, D17 specification items; decomposed and measured overheads in D9; counters and
  Cheddar/MAST export in D10; one model for analysis and code in D6), added "Design rationale" with each choice
  against its alternatives, and Q7 and Q8, on the user's direction. D4 now names rlm's `check::Diagnostic` as
  the shared type, and D12 records the joint note's current state.
- 2026-12-11: added D12, the division between ros-launch-manifest, nano-ros and play_launch; the user ruled
  all eleven of its points as recommended, which also settles Q1.
- 2026-12-11: added D10 (inspection and visualisation in the views real-time engineers use), D11 (editor),
  the roadmap, and Q6, on the user's direction to fold such tools into the plan.
