---
rfc: 0078
title: "An execution-time BOUND is declared per measurement profile — and a measured maximum is not one"
status: Stable
area: workspace-system-model
since: 2026-08
last-reviewed: 2026-11-15
implements-tracked-by: [issue-0404, issue-0259, issue-0403, phase-463]
amends: []
supersedes: []
superseded-by: null
---

# RFC-0078 — An execution-time BOUND is declared per measurement profile — and a measured maximum is not one

## The problem, stated as the consumer sees it

`ros-launch-manifest-sched` (pinned `v0.1.6`, rev `b9f45f1`, when this was
written; `v0.3.14` on 2026-11-13) computes chain
feasibility as

```
sampling_cost_ms = Σ over boundary elements (period_ms + exec_ms)
controllable     = max_latency_ms − sampling_cost
```

`MapperPath::exec_ms` is `Option<f64>`, and nothing outside rlm's own tests
ever sets it. Every boundary is therefore counted as **zero execution time**,
and the pinned version says so out loud:

> `ChainFeasibleWithoutWcet { chain, boundaries_without_wcet }`
>
> This is not a scheduling problem — it is an evidence problem. Absent is not
> zero: the verdict is optimistic by an unknown amount, and reporting it as a
> plain `feasible` would claim headroom nobody measured.

So the warning already exists, already names the boundaries it counted as zero,
and already cites issue 0259 as the standing analysis. What is missing is
somewhere to put the answer. This RFC defines that.

It defines a DECLARATION format only. Issue 0403 defines the MEASUREMENT
artifact (`nros.wcet.measurements/1`); the two are different objects and the
distinction is the spine of this design.

## Decision 1 — a WCET is keyed on a named measurement PROFILE

A declaration names a profile; a board selects one.

```toml
[wcet.profiles.stm32f4-168mhz-release]
cpu        = "cortex-m4f"
clock_hz   = 168_000_000
profile    = "release"
```

The alternatives collapse into this one rather than competing with it:

* **Board id** is a profile with exactly one member. Choosing it forbids ever
  sharing a number between two boards that genuinely share a context, and
  forces a re-measurement campaign per board.
* **Platform family** (`cortex-m4f`) is a profile that lies by omission: the
  family spans clock rates differing several-fold, so the number needs a rate
  anyway — at which point the family plus the rate IS a profile, just an
  unnamed one.

Naming it makes the load-bearing claim explicit: **a WCET belongs to a context,
not to code.** A reader can see which context, and a reviewer can reject a
declaration whose profile does not match the hardware it is claimed for.

### The cost, stated

An extra indirection for the simple case. A project with one board writes a
profile with one member and selects it once. That is the price of not having to
migrate every declaration the first time a second board appears.

## Decision 1b — a measured maximum is EVIDENCE, not a bound

Revised 2026-08-18 after checking this design against the WCET literature. The
first version of this RFC took `max_cycles` from the bench and converted it
straight into `exec_ms`, calling the result a WCET. That is wrong, and the field
is unambiguous about why.

The longest time observed over N runs is a **high-water mark**, not a bound:

> As it is generally impossible to observe all potential executions of a
> real-world program, this approach cannot provide any guarantees about the
> calculated WCET estimate.
> — Wilhelm et al., *The Worst-Case Execution Time Problem*

Measurement-based estimates are optimistic by an unknown amount. Handing one to
a feasibility check is issue 0259's failure in better clothes: 0259 is an ABSENT
number counted as zero; this would have been an UNDER-estimate counted as
measured, which is worse for being hard to see.

So observation and bound are separate fields, and **observation alone converts
to nothing**:

* `max_observed_cycles` — what the bench saw. Evidence.
* `bound_cycles` — an explicit bound, typically from static analysis, the only
  method that yields a guarantee. Wins when present.
* `margin_percent` — the industrial practice of inflating the high-water mark.
  ~20% is the common figure, and the literature is blunt that it has "very
  little justification … save for historical confidence". Requiring it to be
  WRITTEN DOWN does not make it justified; it makes it visible.

A profile with neither yields no `exec_ms`. The declaration is still valid and
still records the measurement — it simply refuses to let the measurement
masquerade as a guarantee.

`coverage` is a free-text field for what the run exercised, and `None` is an
admission rather than an omission. Measurement-based estimation is only as good
as its coverage, and this tree's bench runs fixed synthetic inputs — so a
reviewer seeing `None` should discount accordingly.

## Decision 2 — declare cycles AND the rate; convert at the boundary of our repo

The consumer's slot is milliseconds and that is a **cross-repo design
agreement**, not something this repo may redefine:

> Unit matches `ChainElement::Boundary::exec_ms` (milliseconds, no invented
> WCET).

The measurement, however, is in cycles, and issue 0403's artifact refuses to
convert: `clock_hz` is null and `convertible_to_time: false`, because the bench
cannot read the part's clock.

So the declaration carries **cycles plus the profile's `clock_hz`**, and
nano-ros converts to `ms` when it populates `exec_ms`. Both halves matter:

* Declaring `ms` directly would force the conversion at the point with the
  LEAST information — a human transcribing a bench log, with the clock rate
  held in their head. That is where an invented rate enters, which is the
  failure issue 0404 exists to prevent.
* Declaring cycles ALONE would hand rlm a number in a unit its schema does not
  accept, and rlm has no way to learn the rate.

The conversion is therefore a named, testable step inside this repo, sitting
between two formats that each refuse to guess.

This shape has independent precedent. Eclipse AMALTHEA/APP4MC declares
execution demand in *ticks* — "a generic abstraction of time for software,
independent of hardware … one may think of ticks as clock ticks or cycles" —
and "to obtain execution times, the number of ticks is divided by the individual
frequency of each processing unit". It also carries lower/average/upper bounds
per runnable, where this schema carries min/max observed plus an explicit bound.

### Consequence

A profile without `clock_hz` cannot produce an `exec_ms`. That is correct and
must stay loud: the declaration is still valid, still auditable, and simply not
convertible — the same distinction 0403's artifact already draws.

## Decision 3 — declarations are per BOUNDARY, at the consumer's identity

rlm reports missing WCETs as `boundaries_without_wcet: Vec<String>`, each entry
a `node/path`. A declaration keys on exactly that:

```toml
[wcet.profiles.stm32f4-168mhz-release.boundaries]
"perception_node/on_scan" = { min_cycles = 41_120, max_cycles = 68_940, iterations = 1000 }
```

Two properties follow, and both are the point:

* the warning and the declaration join on the same string, so "what is missing"
  and "what is declared" are answerable by set difference rather than by
  judgement;
* the schema does NOT define how primitives compose into a callback. Issue 0404
  calls that "a much larger claim", and it is: 0403's bench measures
  `crc32`, CDR serialize, `SafetyValidator::validate`, and a callback is not
  their sum without a model of the callback. Those numbers remain diagnostics.

`max_cycles` is what becomes `exec_ms`. `min` and `iterations` are carried for
audit — a max with no spread and no sample count is not reviewable.

## Decision 4 — provenance travels with the number, and staleness is loud

Each declaration carries the conditions 0403 already emits, because a number
whose origin is unknown cannot be invalidated:

```toml
measured_at_commit = "a1b2c3d4e5f6"
counter_valid      = true
source             = "nros.wcet.measurements/1"
```

`counter_valid` is carried deliberately. 0403's bench refuses to emit
measurements when the cycle counter is dead, so `false` should be unreachable
through the sanctioned path — carrying it anyway means a hand-written or
hand-edited declaration cannot quietly claim to be measured.

**Staleness is the harder half.** A WCET measured three commits ago may or may
not still describe this callback, and nothing in a file can know. This RFC does
NOT claim to solve that. It requires only that the commit is recorded, so a
consumer CAN compare and a reviewer CAN ask. A mechanism that decides
automatically when a declaration has expired is deliberately out of scope; the
weaker requirement is one this repo can actually keep.

## The invariant that outranks every decision above

**Absent stays representable, and absent stays the DEFAULT.**

No boundary acquires a WCET by omission, by inheritance from another profile,
or by falling back to a family default. A schema that requires every boundary
to carry a number gets zeros written into it by hand — and then the tree is
back where 0259 found it, with the added problem that the zeros are signed by a
developer and look like evidence.

`ChainFeasibleWithoutWcet` firing is the CORRECT output for an undeclared
boundary. This design's success condition is that the warning names fewer
boundaries over time, never that it stops firing.

## Worked example — SYNTHETIC, and it has to be said plainly

The numbers below are **fabricated**. No run has ever produced a
`nros.wcet.measurements/1` artifact: QEMU does not implement DWT cycle
counting so the bench refuses there, and this tree has no hardware lane. The
example demonstrates the FORMAT and the conversion arithmetic. It is not
evidence that a measurement has ever flowed end to end, and it must not be
cited as such.

```toml
[wcet.profiles.stm32f4-168mhz-release]
cpu       = "cortex-m4f"
clock_hz  = 168_000_000
profile   = "release"
measured_at_commit = "a1b2c3d4e5f6"
counter_valid      = true
source             = "nros.wcet.measurements/1"

margin_percent     = 20.0   # inflates the high-water mark into a bound
coverage           = "fixed synthetic inputs; worst path not established"

[wcet.profiles.stm32f4-168mhz-release.boundaries]
"/perception_node/on_scan" = { min_observed_cycles = 41_120, max_observed_cycles = 68_940, iterations = 1000 }
```

Selected by a board, `/perception_node/on_scan` yields

```
bound  = ceil(68_940 * 1.20)            = 82_728 cycles
exec_ms = 82_728 / 168_000_000 * 1000   = 0.4924 ms
```

Drop `margin_percent` and the same declaration yields NO `exec_ms` — the
observation is recorded and the boundary stays in
`ChainFeasibleWithoutWcet`.

which populates that boundary's `MapperPath::exec_ms`. Every other boundary in
the system stays `None`, and `ChainFeasibleWithoutWcet` continues to name them.

## What this RFC does not decide

* ~~**The file's location and how a board selects a profile.**~~ SETTLED
  2026-08-18 — see "Where a declaration lives" below.
* **The Rust type and its validator.** Deliberately a separate work item so
  this design is reviewable before an implementation makes it expensive to
  revert.
* **Automatic staleness invalidation** — see Decision 4.
* **Whether primitives can ever compose into a callback.** Out of scope, and
  the reason granularity is per-boundary.

## What the literature says this design still cannot claim

Even with a margin, this is a measurement-based estimate, and no margin makes it
a guarantee. The honest description of what a declaration produced this way
carries is "a high-water mark inflated by a number someone chose". Systems that
need a real bound need static analysis (`bound_cycles`), and this schema has a
field for that precisely so the stronger claim has somewhere to go.

Boundary keys are `<node_fqn>/<path_name>` where the FQN is a ROS name — it
begins with `/` and may carry namespaces, so `/perception/front/on_scan` is node
`/perception/front`, path `on_scan`.

## Where a declaration lives (added 2026-08-18)

Both halves are a `[wcet]` section in `system.toml`:

```toml
[wcet.profiles.stm32f4-168mhz-release]
cpu                = "cortex-m4f"
clock_hz           = 168_000_000
profile            = "release"
measured_at_commit = "a1b2c3d4e5f6"
counter_valid      = true
source             = "nros.wcet.measurements/1"
margin_percent     = 20.0
coverage           = "fixed synthetic inputs; worst path not established"

[wcet.profiles.stm32f4-168mhz-release.boundaries]
"/perception/on_scan" = { min_observed_cycles = 41_120, max_observed_cycles = 68_940, iterations = 1000 }

[wcet.select]
flash-stm32f4-disco = "stm32f4-168mhz-release"
```

*Note (2026-11-13):* phase-486 W8 retired `[deploy.*]` and the
`DeployTarget` re-export. The `[wcet.select]` key is now the IMAGE id
(`wcet_profile_for_image`, called from `nros build` with the image id), as the
2026-10-07 amendment below already writes it. The paragraph below is the
reasoning as written.

**Selection is keyed by deploy-target name, not written inside
`[deploy.<target>]`**, and that is a constraint rather than a preference:
`DeployTarget` is a re-export of `ros_launch_manifest_model::system_config::DeployBlock`,
an upstream type carrying `deny_unknown_fields`. A field added there would have
to land in another repository first. Keying a map by target name keeps "a board
selects a profile" true without that dependency.

### Two hard errors, because the alternative is a silent zero

`SystemToml::wcet_profile_for(target)` returns `Ok(None)` for a target with no
`[wcet]` section and for one with no `[wcet.select]` entry — absent is the
default and stays silent. Everything else is an error:

* **`[wcet.select]` naming a profile that does not exist.** Almost always a
  typo, and a typo must not read as "this board has no measurements". A silent
  `None` here would put the model back to counting every boundary as zero,
  which is issue 0259 with the evidence removed.
* **A selected profile that fails `validate()`.** A declaration that exists and
  cannot be believed stops the build rather than evaporating.

Note that `system.toml` carries `deny_unknown_fields`, so before this section
existed a `[wcet]` block was a hard parse error: the authoring path did not
merely lack a reader, it was actively rejected.

## Open question this design cannot close by itself

The keying decision assumes a human can tell whether a profile matches the
hardware in front of them. Nothing here verifies that: a declaration claiming
`clock_hz = 168_000_000` on a part running at 84 MHz is well-formed and wrong,
and would halve every derived `exec_ms`. Detecting it needs the runtime to
report its own clock — which is exactly what 0403's bench could not do, and is
the same gap that leaves `convertible_to_time: false` in the artifact. Any
future work that gives the platform a clock-rate query closes both at once.
Filed as [issue 2616](../issues/2616-wcet-clock-rate-unverified.md).

## Amendment 2026-10-07 — the HOST profile (phase-463 W7)

phase-463 W7 adds a producer that this RFC did not have: a NATIVE image built
with `profile-mode` (only the native C++ umbrella and the host Rust board
resolve it) and run with `$NROS_PROFILE_OUT=<path>` times every executor
callback on the build host. It writes `nros.wcet.measurements/1` (issue
0403's schema), one row per callback, with the following fields:

* `max_observed`, `min_observed`, `mean_observed` and `iterations`, in
  NANOSECONDS of the host's monotonic clock, with `"unit": "ns"` in the file;
* `coverage`: the launch (the executable), the inputs
  (`$NROS_PROFILE_INPUTS`, free text) and the run's duration;
* the set of topics each invocation published (`output_sets`,
  `observed_outputs`);
* no `bound_cycles`, anywhere. D1b stands: a host maximum is evidence and
  converts to nothing.

A host number is a fact about the HOST, not about any image's CPU (D1: a WCET
belongs to a context). So the convention is the following.

1. **A host profile is named `host-<arch>-<profile>`**, for example
   `host-x86_64-release`, and states `clock_hz = 0`: unknown by design,
   because a host clock is not a fact of any image. `nros-cli-core`'s
   `is_host_wcet_profile` recognises the prefix. The `ClockRateZero`
   validation error does not apply to such a profile, and `exec_ms` yields
   nothing for it, which is the right answer.
2. **Only the native image may select a host profile.** `nros build` refuses a
   `[wcet.select] <image> = "host-…"` for any image whose board is not the
   native `posix` board: Zephyr, FreeRTOS, NuttX, ThreadX, bare metal, and the
   host-run RTOS simulators too (`threadx-linux`, `freertos-posix`), whose
   kernel is the thing being modelled. The refusal is
   `WcetSelectionError::HostProfileOnTarget` and names the image, the profile
   and the platform. Tests:
   `a_zephyr_image_selecting_a_host_profile_is_refused` (with a negative
   control: the image-blind resolver accepts the same text) and
   `the_native_image_may_select_a_host_profile_and_it_converts_to_nothing`.
3. **The native image's feasibility check may read a host profile**, which
   gives it a measured number where it had `None`. Issue 0259's
   absent-is-not-zero warning then names only the RTOS profile as absent,
   which is the truth.

What transfers from a host run to the RTOS image is STRUCTURE, not time:

* which callbacks exist, cross-checked one-to-one against the census;
* which topics each timer path actually publishes, cross-checked against the
  contract's `paths.<p>.output`.

`scripts/check-profile-against-census.py` holds both, and its self-test
plants each disagreement on every run.

## Amendment 2026-12-16 — a `pieces` table for the pass tail (#6820)

RFC-0150's S7.R1-tail charges the work a level's pass runs after its
callbacks: each component's `tick`, one set-parameter request, one lifecycle
request. Their execution times are user code and are declared here, but not
under `[boundaries]`. A boundary key is `<node_fqn>/<path_name>`, and rlm
accepts any path name, `tick` included, so `"/n/tick"` could be a path of
`/n` or its tick and nothing in the key says which. A piece is therefore
keyed structurally, by node and kind, in a table of its own:

```toml
[wcet.profiles.stm32f4-168mhz-release.pieces."/perception".tick]
min_observed_cycles = 2_100
max_observed_cycles = 3_400
iterations          = 1000
bound_cycles        = 4_000
suspension          = "none"
```

* The kinds are `tick`, `parameters` (one request, the sum of its on-set
  callbacks) and `lifecycle` (one request with its transition callback);
  any other key under a node is refused at parse.
* Each entry is shaped and validated as a boundary entry is: D1b and D2
  hold unchanged, so an observation with no bound or margin converts to
  nothing, and `bound_method` and `suspension` mean what they mean there.
  The node key must be a node FQN.
* An entry left out is unstated: the analysis names the missing
  `execution-time` fact for that node and kind, never zero.

The declaration carries no version of its own, and the table is optional:
a profile with no pieces writes no `pieces` key, and `WcetProfile` does not
refuse unknown keys, so a reader that predates the table ignores it, which
leaves every piece unstated, the absent default. `source` still names the
bench artifact (`nros.wcet.measurements/1`), which is unchanged: no
measurement tool emits a piece yet (the host profiler times executor
slots, and a tick or a service request is not one), so a `pieces` entry is
written by hand from a measurement taken another way.

### Amendment 2026-12-16 — the reaction hook (#6820 R6, #6714)

The contract monitors' reaction hook is application code the executor runs
under its lock, outside any callback: at the head of the boot level's pass
for each detected hazard and each overdue supervised route, and after a
callback for each supervised route it answered late. Its execution time is
declared here too, in a `hooks` table beside `pieces`:

```toml
[wcet.profiles.stm32f4-168mhz-release.hooks.reaction]
min_observed_cycles = 900
max_observed_cycles = 1_300
iterations          = 200
bound_cycles        = 1_600
suspension          = "none"
```

* It is not a kind under `pieces`, because no node holds it.
  `set_reaction_hook` installs it on one executor, and a generated entry
  installs the application's one hook function on every executor that holds
  the monitor tables, so one entry states the image's hook: the longest run
  over every reaction it starts. A key under a node would name a node the
  hook does not belong to, and would leave it unread under every other one.
* It is not the reaction path's `[boundaries]` entry either (the first
  proposal in #6714). That boundary is the reaction path's own callback,
  which the hook starts or hands off; the hook's synchronous run inside the
  executor is separate code with its own cost.
* `reaction` is the only kind; any other key under `hooks` is refused at
  parse. The entry is shaped and validated as a boundary entry is, and left
  out it is unstated: the analysis names the missing `execution-time` fact
  for the hook wherever something calls it, never zero.
* Like `pieces`, the table is optional and writes no key when empty, so an
  older reader leaves the hook unstated. No measurement tool emits it yet.

## Review (2026-11-13, phase-555 W2)

**Verdict: keep.** Fixed: the rlm pin in the first paragraph now says it
was the pin at writing (`v0.3.14` today), and a note says `[deploy.*]` is
retired, so `[wcet.select]` is keyed by image id.

- Checked against the code:
  - `SystemToml::wcet_profile_for`, `wcet_profile_for_image`,
    `is_host_wcet_profile`, `WcetSelectionError::HostProfileOnTarget` and both
    named tests are in `nros-cli-core/src/orchestration/cargo_metadata_schema.rs`.
    `nros build` calls `wcet_profile_for_image(&image_id, &platform)`
    (`cmd/build.rs:975`). The native board is recognised by platform `posix`.
  - `ChainFeasibleWithoutWcet` and `ClockRateZero`:
    `nros-orchestration-ir/src/wcet.rs`. `$NROS_PROFILE_OUT`: `nros`,
    `nros-cpp`. `scripts/check-profile-against-census.py` exists.
  - `[deploy.*]` and the `DeployTarget` re-export were retired by phase-486 W8
    (comment above `HostTarget` in `cargo_metadata_schema.rs`). The
    "keyed by deploy-target name" paragraph is therefore history; the key is
    the image id, which is what the 2026-10-07 amendment already writes.
- Stale references: issues 0259, 0403 and 0404 and phase-463 are all
  archived.
- Found, not a design question: `HostProfileOnTarget`'s message (a user-facing
  build refusal) prints "phase-463 W7"; RFC-0116's rule keeps ids out of user
  messages. Reported to the manager, not edited here.
- Conflicts: none. RFC-0079 consumes this RFC (budget from WCET) and agrees.
- Status: Draft, though every tracked item is archived. Brief item W1.
- **Stable (2026-11-15, ruling A1(a)).** The one open question, a check of a
  profile's `clock_hz` against the running clock, is
  [issue 2616](../issues/2616-wcet-clock-rate-unverified.md). Automatic
  staleness (Decision 4) and composing primitives are out of scope by
  decision, not open.
