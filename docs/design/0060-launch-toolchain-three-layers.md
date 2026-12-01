---
rfc: 0060
title: "Three layers: spec, resolver, runtime"
status: Stable
area: workspace-system-model
since: 2026-07
last-reviewed: 2026-11-14
implements-tracked-by: [phase-312, phase-332, phase-486]
supersedes: [0059]
superseded-by: null
---

# RFC-0060 — Three layers: spec, resolver, runtime

**Status:** Stable (2026-07-28; amended 2026-10-10, revised 2026-10-12 — [what the SystemModel may carry](#amendment-2026-10-10--what-the-systemmodel-may-carry-and-where-nano-ross-own-facts-go); amended 2026-11-14: [the stock node interfaces are on by default](#amendment-2026-11-14-the-stock-node-interfaces-are-on-by-default))
**Supersedes:** [RFC-0059](archived/0059-launch-toolchain-split.md) (launch-toolchain-split) — this is the
repository-level answer to the same problem RFC-0059 framed at crate level.
**Motivated by:** issue 0285 (a PATH-resolved `play_launch` broke every
platform's fixture build), issue 0293 (two parsers for one file), and the
submodule drift that bit three times during the 0285 work.

## Amendment (2026-11-14): the stock node interfaces are on by default

The 2026-10-10 table below says nano-ros "defaults them off" of the
parameter services. That default is reversed. User ruling 2026-11-13
(phase-556 W13, option (c)): every image on every board serves the six
parameter services and publishes `/rosout`, as an rclcpp node does, unless
it opts out with `node_interfaces = "none"` in `[system]`,
`[image_defaults]` or `[image.<id>]` (the most specific table wins). The
policy is one constant, `nros_orchestration_ir::node_interfaces::
DEFAULT_NODE_INTERFACES`, and every reader of the declared capability list
goes through `effective_features`.

What this amendment does not change: the switch is still a nano-ros build
fact, so it lives in `system.toml` and the overlay `nros.toml`, never in the
SystemModel (the rule below). Divergences from stock, recorded with the
ruling: `/rosout` is VOLATILE (rcl's is TRANSIENT_LOCAL), and a node does not
subscribe to `/parameter_events` (decided in phase-556 W11; RFC-0036). The
stock set also declares `use_sim_time` (the `sim_time` axis, phase-556 W11).
The opt-outs are exactly
three: the Pico W (its board budget holds one service server), PX4, and the
RTIC entry, which registers neither interface (issue 2559). The XRCE images
that state their service-server cap raise it by six per node instead (user
ruling 2026-11-14).

## Amendment (2026-10-10) — what the SystemModel may carry, and where nano-ros's own facts go

**The layers, the repositories and the linking rule are unchanged. This
amendment rules on the CONTENT of the artifact that crosses the layer 2 →
layer 4 seam.** Work items, retirement and migration: [phase-486](../roadmap/archived/phase-486-launch-model-boundary.md).

### The rule

> **The SystemModel holds what any realizer reads with the same meaning:
> the system's topology, its platform-agnostic contract, and its scheduling.
> A fact that means something to one realizer's BUILD belongs to that
> realizer's own layer, never to the model.**

The test is asked per field: *would play_launch on Linux, given this field,
do the same thing nano-ros does with it?* If the field has no Linux meaning,
or a different one, it fails.

The model is shared by two realizers (rlm's own crate description: "shared by
play_launch (Linux runtime) and nano-ros (embedded build)") and by any later
one. A realizer-specific field in it costs every other realizer twice: it
carries a field it must ignore, and it cannot tell an ignored field from a
missing one.

### What failed the test, measured 2026-10-10

`ros_launch_manifest_model::system_config::SystemConfigToml` (rlm `v0.1.40`,
unchanged at `v0.1.49`) parses nano-ros's `system.toml` — its own doc comments
name the owner: "nano-ros `[lifecycle]`", "nano-ros `[param_services]`",
"nano-ros `[[component]]` rows". `apply_to_launch` projects it into the model:

| `system.toml` input | model field | verdict |
| --- | --- | --- |
| `[system] features`, `[param_services]` (sugar for `features = ["param_services"]`) | `execution.features` | **fails.** nano-ros capability switches. In ROS every rclcpp node has parameter services unless its CODE opts out (`start_parameter_services`); nano-ros defaulted them off (on since the 2026-11-14 amendment, with a per-image off switch). Opting out is nano-ros build policy |
| `[lifecycle] autostart` (system-wide, `none\|configure\|active`) | each lifecycle node's `lifecycle_autostart` (copied by play_launch's resolver, `resolve/src/model.rs`, not by `apply_to_launch`) | **the TABLE fails; the per-node FIELD passes.** Managed nodes are ROS; Jazzy `launch_ros` `LifecycleNode(autostart=True)` drives one node to `active` (verified against the `jazzy` branch). Humble has no `autostart` at all. A system-wide default is nano-ros boot policy |
| `[deploy.<n>]` `board` / `kind` / `framework` / `profile` / `optimize` / `features` / `[deploy.<n>.nros]` | `execution.deploy.<n>.target = mcu:<board>`, `.extra` | **fails.** These describe a build. rlm's own comment says so ("describes a BUILD"), and nano-ros already moved them out of placement: `[image.*]` (phase-383, RFC-0065 D6) and `[board_config.*]` (RFC-0072 §5). No tracked `system.toml` writes `[deploy.*]` today (0 of 189) |
| `[host.<n>]` (`nodes`/`launch` scoping, `domain_id`, `locator`) | `execution.deploy.<n>` `domain` / `locator` / `rmw` | **passes** — which machine runs which node, on which bus, is topology. The table's KEY (`extra.host_name`) is read by nothing and leaves with `extra` |
| `[tasks.*]`, `[[component]] group_tasks` | `execution.tasks`, `execution.bindings` | **passes** — scheduling, in the shared `sched` schema |
| `[[component]] params` / `params_files` | `structure.nodes[].params` | **passes** — ROS parameter values |
| `[system] rmw` / `domain_id` / `locator`, `[[transport]]` (both retired by [RFC-0109](0109-network-config-layers.md); sessions are `[[domain]]`), `[[bridge]]` | `execution.deploy`, `transports`, `bridges` | **passes** — ROS environment and topology |

So four things leave the model: `execution.features`, the system-wide
lifecycle default, `execution.deploy.<n>.extra`, and `execution.deploy.<n>.target`.

*Revised 2026-10-12.* The 2026-10-11 correction kept `target = mcu:<board>`
as placement on the premise that "play_launch reads it as not mine". Measured
on play_launch `main` with `git grep`: **nothing in play_launch reads
`execution.deploy` at all** — not `target`, not `Mcu`, not `extra`. And its
one writer is `[deploy.<n>] board`, which no tracked `system.toml` uses
(0 of 218). nano-ros's two board-slice readers (`codegen/entry/mod.rs` and
`nros::main!`, issue 0358's duplicate) therefore act only on a table nobody
writes. `target` leaves with the rest of `[deploy.*]`, and the two readers
are deleted rather than moved. Per-node placement that DOES change behaviour
(`domain`, `locator`, `rmw`, from `[host.*]` and `[system]`) stays.

### Where they go: a nano-ros OVERLAY beside the model

`nros configure` already writes the model to `<ws>/build/nros/models/<bringup>/`,
located through `nros_orchestration_ir::model_location`. It now also writes
**`nros.toml`** in the same directory: the nano-ros facts resolved from
`system.toml` by nano-ros's own strict parser
(`nros_cli_core::orchestration::cargo_metadata_schema::SystemToml`,
`deny_unknown_fields`). It is located by the same helper, so a build step that
can find the model can find the overlay, and no consumer derives a second
path. Its first contents:

- the capability switches **per image** — `[image.<id>] features`, defaulting
  to `[image_defaults] features`, then to `[system] features`. Per image
  because the cost is per image: `examples/workspaces/features` says in a
  comment that its switches are "NATIVE ONLY" and an embedded image must opt in
  separately, which a system-wide list cannot state;
- the lifecycle boot default (`[lifecycle] autostart`), applied by nano-ros
  only to lifecycle nodes whose own `lifecycle_autostart` the model left
  unset;
- whatever later fact fails the test above. The overlay is the one place a
  nano-ros build fact travels with the model; nothing new goes into the model
  to save writing it.

**Why a second artifact and not a second parse.** The six readers of
`execution.features` (`entity_facts`, `codegen entry`, the entity inventory's
`InfraServices::from_model`, `model_ingest`, `leaf_system`, `nros::main!`)
receive the MODEL, not `system.toml`. Making each of them find and parse
`system.toml` would be six locators and six parses of one file. One overlay,
written where the model is written, keeps it one of each.

### The lifecycle fact has the right shape already

`structure.nodes[]` carries `lifecycle: bool` and `lifecycle_autostart:
Option<Autostart>` (`None | Configure | Active`). That stays. Its inputs
change:

- the launch file — `<lifecycle_node autostart="true">` and Python
  `LifecycleNode(autostart=True)` → `Active`. play_launch's parser handles
  neither today: its `attr_spec.rs` says the `lifecycle_node` element is not
  dispatched at all. (play_launch phase 86.)
- the contract's `lifecycle: true` → `lifecycle`.
- nothing from a system-wide table.

`Configure` stays in the enum. A launch file can state only `Active` or
nothing, but "configure and wait" is meaningful to any lifecycle manager,
play_launch included, so it is not nano-ros-specific — only its system-wide
DEFAULT is.

### rlm owns a neutral system config, and nano-ros extends it

*Revised 2026-10-12.* rlm is agnostic to its realizers, so its
`SystemConfigToml` stops being a lax copy of nano-ros's file (issue 0293's
two parsers for one file) and becomes rlm's own format for the SHARED layers
only: `[system]` `rmw`/`domain_id`/`locator`, `[host.*]`, `[tasks.*]`,
`[[component]]`, `[[transport]]`, `[[bridge]]`. **Every other table is
ignored by design**, and rlm's doc comments name no realizer (rlm
`docs/model-boundary.md`, revised the same day).

nano-ros then parses each key ONCE: the shared keys through rlm's struct,
its own tables (`[image.*]`, `[image_defaults]`, `[board_config.*]`,
`[lifecycle]`, `[system] features`) through `SystemToml`, both from the same
parsed document. Strictness is kept on the UNION: a key that neither struct
declares is refused by name. Not with `#[serde(flatten)]` — serde does not
support it together with `deny_unknown_fields` — but by collecting what each
deserialiser ignored (`serde_ignored`) and refusing the intersection.

Until nano-ros's readers have moved (phase-486 W3), rlm keeps PARSING the
nano-ros keys into nothing, so a valid nano-ros `system.toml` never fails to
resolve mid-migration. A model written before the change still LOADS: the
model types have no `deny_unknown_fields`, which is how rlm already retired
`jitter_ms` (rlm phase 68). Removing writes needs no schema bump; rlm's
`SCHEMA_VERSION` is 2 since `v0.1.51` for an unrelated reason (list
parameters), which phase-486 W7 must absorb.

### Consequence for RFC-0100

The 2026-10-09 ruling (a model-only parameter-store fact earns a file of its
own) loses its premise: the store switch is an overlay fact, and launch
parameter seeds and contract `params:` are model facts. RFC-0100's
[Ruling, 2026-10-10](0100-rmw-agnostic-sizing-model.md#ruling-2026-10-10--a-stated-fact-earns-a-file-whatever-it-came-from)
restates the file rule over both inputs and retires the exception.

### What this does not change

`[host.*]` placement and play_launch's `<arg>` + `if=` + `host:=` are two
spellings of one topology fact; both pass the test, and reconciling them is
out of scope here. `[tasks.<n>.<rtos>]` sub-tables carry platform numbers into
the model where play_launch keeps them in per-target platform files
(`<stem>.system.<target>.yaml`); scheduling is in the model by this rule, and
moving nano-ros onto platform files is play_launch's Phase 41.6, not this
amendment.

## Amendment (2026-08-02) — two repositories, not three

**The three LAYERS and the linking rule are unchanged and not in question. The
repository COUNT changes: layer 2 (`ros-launch-resolve`) folds into the
`play_launch` repository as a separate cargo WORKSPACE.** The toolchain is now
**two repositories** — `play_launch` (layers 2 + 3, two cargo workspaces) and
`ros-launch-manifest` (layer 1, the shared schema) — across **three cargo
workspaces**. Everywhere below that says "three repositories", read "three
workspaces, two repositories".

**Why the repository boundary was the part not paying for itself.** The
isolation this RFC actually depends on comes from two other boundaries, both of
which survive folding:

- **Cargo workspace** — `play_launch`'s root manifest `exclude`s layer 2, so the
  `rclrs` / `rosidl_runtime_rs` patches and the colcon-generated crates never
  enter the resolver's dependency graph (this IS Invariant 1 below).
- **Process** — the resolver is a binary (`nros-launch-resolve`), so `libpython`
  never enters the `nros` link. This is what keeps the shipped `nros` libc-only.

What did NOT survive was the three-level submodule nesting the split created
(`play_launch` → `ros-launch-resolve` → {`play_launch_parser`,
`ros-launch-manifest`}): during the 2026-07-31 `machine=` removal it produced a
dropped pointer bump, two agents racing on one submodule tree, and three commits
whose only content was moving a pointer — the exact drift class (issue 0285)
this RFC cited as motivation, reproduced one level deeper. Measured from a clean
clone, ROS env stripped (play_launch side, 2026-08-02): `ros-launch-resolve-cli`
has **0 of 294 deps** from `rclrs`/`rosidl`, builds in **11.6 s**, links **0**
ROS/rcl/rmw/ament shared libs, links `libpython3.10` (required for `.launch.py`),
and resolves both `.launch.xml` and `.launch.py` with no ROS sourced — the
workspace + process boundaries alone keep the resolver ROS-free. `$(find-pkg-share)`
still needs `AMENT_PREFIX_PATH` at runtime, a launch-file property unchanged by any
of this.

**Reject-reasons considered and cleared (the "any is sufficient to reject" gate,
2026-08-02):**

- *Independent release cadence* — layers 2 and 3 already move together (both link
  rlm, and layer 3 depends on layer 2); a shared repo matches how they change.
- *Access control* — same maintainers on both; no boundary being protected.
- *CI cost* — `cargo build -p ros-launch-resolve-cli` touches only layer 2's
  workspace; play_launch's C++ container, `play_launch_msgs` and web UI are never
  built by a resolver build.
- *A bigger pinned tree* — pinning `play_launch` vendors those runtime dirs
  alongside the resolver, so the checkout grows. Nothing builds them; the cost is
  inert disk. Weighed against a recurring, agent-tripping drift class, accepted.

None is blocking → **accepted.** rlm stays its own repository (the shared schema,
publish still deferred per the 2026-07-28 decision below).

**Sequencing (phase-332).** play_launch phase-55 W1 lands the merged tree FIRST
(layer 2 inside play_launch); then nano-ros repoints
`packages/cli/third-party/ros-launch-resolve` at the `play_launch` repo (W1) and
depends `ros-launch-manifest` by tag to flatten the nesting (W2). Status stays
**Stable** — this narrows the repository count, not the design.

## Summary

Split the launch toolchain into three **layers** along the line of **what a
consumer must be able to link** — housed in two repositories (see the Amendment
above; layer 2 lives in the `play_launch` repo as an excluded cargo workspace):

```
ros-launch-manifest      spec, theory, proofs, and the algorithms over them
        ↑                serde/toml/yaml — no ROS, no Python
ros-launch-resolve       ROS launch tree -> SystemModel        (NEW)
        ↑                + CPython (for .launch.py) — no rclrs, no colcon
play_launch              the Linux runtime and its binary
                         + rclrs, generated msgs, colcon
```

Strictly linear. nano-ros and future descendants depend on layers 1–2 and
never on layer 3.

## Problem

Three concrete failures, all observed rather than hypothesised.

**1. Descendants must link the runtime to reach the resolver.** The
launch-tree → `SystemModel` pipeline lives inside play_launch's `play_launch`
crate, alongside `member_actor`, `web` and the ROS graph client. nano-ros wants
only the pipeline. Before the `runtime` feature gate landed (2026-07-27), a
nano-ros helper linking it required `rclrs` and `play_launch_msgs` — and
`play_launch_msgs` is not a registry crate at all: `colcon-cargo-ros2`
generates it from the ament environment, which is why it is pinned `"*"`. So
"use the resolver" implied "install ROS and run play_launch's colcon setup",
for users nano-ros targets who have neither.

**2. The spec is vendored twice.** nano-ros carries
`packages/cli/third-party/ros-launch-manifest`, and play_launch carries
`src/ros-launch-manifest`. The two pins drift. During the 0285 work this
produced three separate incidents, including one where play_launch's own source
referenced a `ros-launch-manifest` field its pin predated.

**3. The contract is a CLI surface.** Because the pipeline is not linkable,
nano-ros shelled out to a `play_launch` binary found on `$PATH` — where an
unrelated ROS 2 record/replay tool of the same name won, and every platform's
`build-examples` died inside a cmake configure (issue 0285). Issue 0293's
`system.toml` divergence is the same disease: two implementations of one
contract, drifting because nothing links them together.

## The boundary that matters

Not "spec versus implementation", and not "ROS-related versus not" — almost
everything here is ROS-shaped. The load-bearing question is:

> Can this be linked into a portable binary with no CPython, no ROS install
> and no colcon?

That line falls in a specific place, and the code already respects it.
`ros-launch-manifest-sched` documents the contract on `MapperInput`:

> *"already flattened by the caller against the launch DAG … tie-breaks are the
> caller's job — it has the DAG; this crate stays FQN-string-based and
> dependency-free"*

So the scheduling algorithms never see ROS launch data. Two adapters feed them:
`play_launch/ros/sched_loader.rs` (from a launch tree) and
`nros-orchestration-ir/mapper_input.rs` (from a `SystemModel`). That is
dependency inversion, already built and already relied upon — which is why
layering these repos introduces no cycle. Verified: **rlm has zero dependencies
on play_launch.**

## Design

### Layer 1 — `ros-launch-manifest` (unchanged repo, unchanged contents)

Spec, theory, and the algorithms and checkers over them.

| crate | LOC | role |
| --- | --- | --- |
| `types` | 4027 | format AST + the parser for **its own** manifest format |
| `model` | 2572 | `SystemModel` schema + placement semantics |
| `sched` | 3983 | scheduling spec + mappers (`chain_aware_rank`) |
| `check` | 7062 | contract checker (z3) |

`docs/` already holds `contract-theory.md`, `contract-verification.md` and
`scheduling.md` — the proofs live with the spec they discharge.

**`check` stays here** even though it carries z3, and the reasoning is worth
recording because the intuition points the other way. rlm is a four-crate
workspace, so a consumer that depends on `model`/`sched`/`types` never builds
z3 — verified: no nano-ros crate depends on `ros-launch-manifest-check`, and z3
never enters the `nros` binary's graph. The cost is paid by whoever *runs* the
checker, which is layer 2 either way (`nros-launch-resolve`'s lock already
contains `z3`, because a `SystemModel` is by definition a checked one). Moving
`check` would relocate source without removing weight, and would separate the
contract theory from the code that discharges it — the exact split that
produced issue 0293.

**`types::parse` also stays.** It parses rlm's *own* manifest format. The
ROS-coupled parser is `play_launch_parser` (launch XML / `.launch.py`, pyo3),
which is a layer-2 concern.

### Layer 2 — `ros-launch-resolve` (new; a cargo workspace in the play_launch repo per the Amendment)

The ROS-coupled adapter: a launch tree in, a checked `SystemModel` out. Needs
CPython for `.launch.py`; needs no ROS graph, no generated messages, no colcon.

```
ros-launch-resolve/
├── parser/      play_launch_parser (pyo3)      launch XML / .py -> LaunchDump
├── resolve/     ~12.3k lines lifted from play_launch:
│                  manifest_loader 3701 · sched_loader 3118 · model_builder 1280
│                  sched_derive 955 · chain_checks 826 · causal_graph 727
│                  manifest_graph 494 · launch_dump 353 · causal_dag_global 331
├── cli/         the resolve / contract / dump / plot verbs (~1.0k)
└── third-party/ros-launch-manifest    (the one rlm pin)
```

That this is separable is not a guess: the `runtime` feature gate added on
2026-07-27 already builds exactly this subset with
`--no-default-features`, and `nros-launch-resolve` links it today to resolve
real launch files with no ROS environment present. The feature flag becomes
unnecessary once the boundary is a crate boundary — it was simulating one.

### Layer 3 — `play_launch` (existing repo, narrowed — now also hosts layer 2's workspace)

The Linux runtime and its binary, focused on ROS execution:

```
member_actor 6160 · execution 3414 · runtime_enforcement 1893 · monitoring 1827
web 1807 · interception 861 · diagnostics 373
commands: run 653 · replay 1405 · signal_handler 578 · manifest 350
+ play_launch_{msgs,container,interception}, spsc_shm, wasm_*, vendor/*
```

It depends on layer 2 for resolution rather than owning it.

### Layer 4 — consumers

nano-ros pins **only** `ros-launch-resolve`; rlm arrives transitively. Its
helper binary (`nros-launch-resolve`, issue 0285) keeps its role and its
absolute-path invocation. `nros-macros` continues to link rlm's `sched`
directly, so the proc-macro path stays light.

## Consequences

- nano-ros's pins go 2 → 1, and `vendor/{ros2_rust, rosidl_runtime_rs,
  rcl_interception_sys}` plus `play_launch_msgs` leave its graph entirely.
- The colcon prerequisite disappears for descendants instead of being
  feature-gated around.
- One rlm pin in the tree below any consumer, so the drift class in problem 2
  cannot recur by construction.
- play_launch gets smaller and its purpose becomes statable in one line.

## Endpoint wiring is AUTHORED, not derived (issue 0973)

A resolved `SystemModel`'s `structure` carries `scopes` and `nodes` from the
launch tree. It carries `topics`, `services` and `actions` ONLY when a contract
resolves for that scope: `model_builder` fills those three from a
`ManifestIndex`, and `manifest_loader` builds that index from two channels — the
**provider sidecar** `<stem>.contract.yaml` beside `<stem>.launch.xml` (on by
default; `--no-provider-contracts` disables it) and an **overlay** root
(`--contracts <dir>`). Nothing derives endpoints from launch XML, because a
launch file names nodes and does not say what they publish or serve.

**So the input a user authors to make a model describe wiring is
`<bringup>/launch/<stem>.contract.yaml`, and there is no other one.** Absent it,
a consumer asking "how many service servers does this system have?" gets an
ABSTENTION, and that is the designed answer rather than a failure. Absent it,
"the model does not say" and "the system has none" are the same silence, which
is why every consumer of these maps must abstain rather than report a zero.

This is written down because the empty maps read exactly like a resolver bug,
and one instance genuinely was (the loader silently dropped `actions:`, fixed by
R1-P2). Anyone who finds them empty again should check for a contract file
before searching the resolver.

### The measurement, and why it is dated rather than quoted as a constant

Re-measured 2026-09-06 by resolving every launch file in the tree
(`nros-launch-resolve <launch-file> -o <model>`, then testing whether any of
`structure.{topics,services,actions}` is non-empty — the same test
`entity_facts::describes_wiring` applies):

```
*.launch.xml                     : 122
*.contract.yaml                  :   5
launch files that resolve alone  : 114   (8 need a sourced/built workspace)
  models that DESCRIBE wiring    :   5
  models that describe none      : 109
```

The 5 are exactly the 5 with a contract beside them, all under
`examples/workspaces/cpp/src/demo_bringup/launch/`. Resolving one of those with
`--no-provider-contracts` returns it to `topics=0 services=0 actions=0`, which
is the control that makes the count mean something: a probe that can only report
zero would be indistinguishable from this one on the other 109.

**The count is not the design; the correspondence is.** It read `0 of 119` when
issue 0973 was filed and answered (2026-09-01 / 09-03) and moved the day
phase-412 landed. What does not move is *wiring ⟺ an authored contract*. Quote
the invariant; re-measure the count.

### phase-412: the contract sidecar is the ONLY route, not an alternative

The earlier text here recommended a per-component route instead — the
`nano_ros_node_register(... ENTITIES ...)` list, which issue 0900 used because
it needed no contract file. **That route is retired.** phase-412 made `ENTITIES`
a `FATAL_ERROR` naming this file, for the reason a per-component list could not
fix: it is hand-maintained beside the code with nothing comparing the two, and
on the safety island it drifted (six subscriptions declared for a node that
creates seven — every derived pool short by one, failing at boot as
`Backend("rmw_ret error")`).

So the two artifacts a reader might expect to find under this name are one
artifact. `<stem>.contract.yaml` is simultaneously the resolver's wiring input
and the per-system replacement for `ENTITIES`; `nros dev image entity-inventory
--model` reads the same file through the model. A consumer that wants per-image
entity counts authors a contract — there is no second source to fall back to,
and an image with none keeps its configured `NROS_EXECUTOR_MAX_CBS` exactly as
it did before phase-403.

One asymmetry to know before writing a consumer: **a timer lives outside
`structure`.** The contract spells it `paths: … trigger: { timer: { rate_hz: N
} }`, which the resolver flattens to a `contracts.node_paths` entry with no
`input`, and `EntityInventory::from_model` counts it from there. A predicate
that looks only at `structure.{topics,services,actions}` — which is what
`entity_facts::describes_wiring` does — therefore reads a timer-only contract as
"nothing authored". The two predicates disagree by exactly that case; issue 1140
carries it.

## Invariants to preserve

Two properties, both learned by violating them this week:

1. **Layer 2 must resolve under plain `cargo`.** play_launch's workspace cannot
   (`composition_interfaces` and friends are colcon-generated), which means a
   path dependency there cannot be `cargo test -p`'d from a consuming
   workspace. Code moved into a crate that cannot be tested standalone silently
   loses its tests — `input_path_string` was written twice for this reason
   before landing in rlm where it runs.
2. **`build_model` separable from `build_checked_model`,** so a consumer that
   cannot tolerate z3 can opt out at the point the cost is paid, without a
   repository move.

## Alternatives considered

**Move `sched`/`model` into play_launch.** Rejected: `nros-macros` calls
`chain_aware_rank` at proc-macro time in every nano-ros build, so play_launch
would become a compile-time dependency of every user, dragging pyo3, z3 and
colcon into a proc macro.

**Keep two layers, rely on the `runtime` feature.** This works today but leaves
the resolver's dependencies a property of a flag rather than of the package
graph — one `default = ["runtime"]` away from silently re-coupling, and it does
not address the double-vendored spec.

**Publish rlm to crates.io instead of vendoring.** Complementary, not
alternative, and worth doing later: rlm is dependency-light and would remove
submodule pins for the spec layer entirely. Out of scope here because it
constrains release cadence.

## Decisions (2026-07-28)

**1. rlm is vendored as a submodule; publishing is deferred behind a trigger.**

None of rlm's four crates is publishable as written — none carries a `license`,
and only `model` carries a `description`; crates.io requires both. Beyond
metadata, publishing imposes a release cadence, and rlm's schema moved four
times in two days (`DeployBlock.launch`, `machine=` placement,
`input_path_string`, ordered param sources). Each would have needed a version
bump and a publish before any consumer could move.

The drift that motivated this RFC came from **two copies**, not from vendoring:
three layers leave exactly one, inherited transitively, so the failure mode
closes either way. Metadata is added now as prep; the trigger to publish is W4
closing plus the 0293 SSoT work landing — i.e. when the schema stops moving
weekly.

Consequence to accept with it: nano-ros links rlm directly as well
(`nros-macros` → `nros-orchestration-ir` → `sched`), so until rlm is published
that path-dep runs through
`third-party/ros-launch-resolve/third-party/ros-launch-manifest`. One copy, no
drift, but an ugly path — and the strongest argument for publishing sooner
rather than later.

> **Since phase-332 W2:** the nested path is gone. Every nano-ros crate reaches
> rlm as a git-TAG cargo dependency, one tag across the tree (`v0.3.14` on
> 2026-11-13; read it with `git grep 'ros-launch-manifest.*tag' -- '*/Cargo.toml'`).
> rlm is no longer a submodule here. The publish decision below is unchanged.

**2. The parser keeps its name, and the premise for renaming was wrong.**

An earlier draft of this RFC said renaming "touches the pyo3 module name". That
is not true: the Rust crate (`crates/play_launch_parser`) and the Python
extension (`crates/python`, package `play_launch_parser_python`) are separate
crates, and the resolver depends only on the former. They rename
independently.

The actual objection is ownership. `play_launch_parser` is its own repository
(`jerry73204/play_launch_parser`), vendored by play_launch and now by this
layer — it was never part of play_launch. It has Python users importing
`play_launch_parser` directly. Renaming an upstream project to suit our
repository layout would break them for our convenience. If the name should
change, the honest form is a neutral `ros_launch_parser` decided upstream on
its own timeline, not folded into phase-312.

**3. play_launch keeps a `resolve` verb that delegates to layer 2, with a
deprecation line.**

nano-ros no longer calls it, but simple-autoware-safety-island does — and not
only in prose: the command is embedded in
`sentinel_bringup/launch/pilot.launch.xml` as the documented recipe for
regenerating that model. Since play_launch depends on layer 2 after W3 anyway,
forwarding costs almost nothing, while dropping the verb breaks a live
workflow.

Issue 0285 is the argument from the other side: that whole bug presented as
`unrecognized subcommand 'resolve'` surfacing inside a cmake configure.
Removing a verb people invoke reproduces exactly that failure shape with us as
the cause. The verb stays, prints one line naming `ros-launch-resolve`, and is
dropped in a later release once the downstream recipe has moved.

## Open questions

None. The publishing question is decided below.

## Decision — rlm stays vendored; no crates.io publish (2026-07-28)

Both triggers recorded above have now fired (W4 closed, the 0293 SSoT work
landed), and the answer is still **no**: rlm remains a submodule (since
phase-332 W2, a git-tag dependency; see the note under Decision 1).

Publishing buys one thing — it would remove the nested path-dep
`third-party/ros-launch-resolve/third-party/ros-launch-manifest` that
`nros-cli-core`, `nros-macros` and `nros-orchestration-ir` currently spell. That
path is ugly, but it is ONE copy and it cannot drift, which was the actual
problem this RFC set out to solve.

What publishing costs is release cadence. Every spec change would need a
version bump and a publish before any consumer could move, and the schema is
still moving: `DeployBlock` gained `launch`, then `machine=` placement
semantics, then `Serialize` + `deny_unknown_fields`, all within a week. Paying
a publish round-trip for each of those would have slowed the very work that
made the schema correct.

The metadata added for publishing (license, description, workspace-inherited
version/repository) stays — it is correct regardless, and it means the decision
is reversible with one `cargo publish` when the cadence justifies it. Revisit
when rlm's schema has been stable for a release cycle, or when a consumer
outside this org needs it.
