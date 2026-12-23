---
rfc: 0047
title: "Unified sched-context binding via callback groups — code-declared groups, config-assigned tiers"
status: Draft
area: workspace-system-model
since: 2026-07
last-reviewed: 2026-12-23
implements-tracked-by: [phase-272, phase-273]
supersedes: []
superseded-by: null
---

# RFC-0047 — Unified sched-context binding via callback groups

> **Phase 536 W1 (rlm v0.3.10):** the `system.toml` keys are `[tasks.<name>]` and `[[component]] group_tasks` (a tier is a task, play_launch phase 99); the examples here use them. `[tiers.*]` and `group_tiers` are refused since rlm v0.3.11 (phase 536 W3), naming the new key and `play_launch migrate`. The prose and nano-ros's own names move in W2: a tier is a **sched task** in nano-ros's own API (`sched_task` / `SchedTask`), recorded in RFC-0052 "Names" (phase 536 W0).

## Summary

Scheduling in nano-ros binds a callback to a **sched-context** (a sched task: priority + spin period). This
RFC makes that binding **one mechanism across Rust, C, and C++**, at the granularity ROS 2 uses — the
**callback group** — with the group *structure* declared in code and the group→sched task *policy* declared
in the workspace `system.toml`. A callback group is a first-class object created from the node
(rclcpp/rclrs shape); entities are created *in* a group; the workspace maps each group name to a sched task;
the executor holds a config-seeded `group → sched_context` table and binds each callback to its
group's context at registration. No group names live in a package manifest — the group name is
declared in code (like a topic name) and referenced by `system.toml` (like a topic QoS override), so a
node package stays portable across workspaces.

**Delivery is in two phases.** phase-272 (landed) shipped the degenerate case — a `node_name →
sched_context` table looked up at the single `Executor::node_builder(name)` site, giving per-**node**
sched task binding for C/C++ + rclcpp-shape (resolved #124). phase-273 generalizes it to per-**callback-
group** binding with the first-class group API + the `system.toml`-owned group→sched task assignment, and
routes the Rust path through the same table.

## Motivation / problem

Two problems, one mechanism fixes both.

**1. Fragmented + coarse binding (phase-272 recap).** Sched task binding was done four different ways
(Rust `run_sched_tasks`/per-callback `bind_handle_to_sched_context`, C/C++ `NodeBuilder::sched`, rclcpp-shape
= nothing → #124). phase-272 unified the *node-level* case behind a `node_name → sched_context` table
resolved at `node_builder(name)` (every node funnels through it, RFC-0046). But that table is
**per-node** — one sched task per node — while the Rust path is **per-callback**: a single node can put a
fast control loop and slow telemetry on different sched tasks. The per-node table can't express that. Unify
*up* to per-callback-group, not down to per-node.

**2. Non-portable coupling.** The group→sched task binding lives in the **package manifest**
(`callback_groups = [{ id = "ctrl", tier = "high" }]`), but sched task names (`[tasks.high]`) are defined in
the **workspace** `system.toml`. A reusable package (RFC-0026: packages are copy-out portable) thus
hardcodes a name that only exists in one workspace — move it elsewhere and the binding dangles. This
inverts ROS 2's own split.

**ROS 2 practice** (docs: Using Callback Groups; About Executors): a callback group is created **in
code** from the node (`create_callback_group(MutuallyExclusive | Reentrant)`); its type is about
*concurrency*, never priority; entities join a group via options (`options.callback_group = g`);
**where a group runs — thread/priority — is decided at composition/deployment** (`executor
.add_callback_group(g, node)` / a per-group executor thread), NOT in the package. Structure is code;
deployment is composition. nano-ros should match: **groups in code, sched tasks in `system.toml`.**

## Design

### The callback group (code, first-class — rclcpp/rclrs shape)
A group is created from the node and named; entities are created in a group; omitting the group uses
the node's default group.

```rust
// Rust (rclrs-shaped)
let ctrl = node.create_callback_group("ctrl");
node.create_timer_in_group(&ctrl, period, on_tick);
node.create_subscription_in_group(&ctrl, "/cmd", on_cmd);
```
```cpp
// C++ (rclcpp-shaped, ComponentNode)
auto ctrl = create_callback_group("ctrl");
create_wall_timer(ctrl, 10ms, &Ctrl::on_tick);
```

The group **name** is the join key. It is declared in code — exactly like a topic name — and is the
only thing `system.toml` references. (The concurrency *type* — MutuallyExclusive/Reentrant — is a
follow-up; see Open Questions. Groups carry only a name + sched task binding for now.)

### Group → sched task lives in `system.toml` (deployment, by-name), never in a package manifest
The package declares **no** group list — the groups come from code, self-registering at runtime like
publishers/subscribers do. The workspace binds them, by name, the same way a launch QoS override
references a code-declared topic:

```toml
[[component]]
pkg = "ctrl_pkg"
name = "control_node"
group_tasks = { ctrl = "high", telem = "low" }   # a group with no entry → the default sched task

[tasks.high]  spin_period = "1000us"   [tasks.high.posix]  priority = 80
[tasks.low]   spin_period = "10000us"  [tasks.low.posix]   priority = 10
```

A group named in code but absent from `group_tasks` runs on the default sched task — harmless, exactly like
a topic with no QoS override. The manifest form this replaced (`callback_groups = [{ id, tier }]` in a
node's `[package.metadata.nros.node]`) was honoured for one release with a `[WARN]`; it is now refused
at parse, naming the package and the `group_tasks` line to write, because nothing reads it and a
binding accepted-then-dropped would silently run every group on the default sched task. A typo'd name in `system.toml` simply never matches — same failure mode
(and same discipline) as topic-name overrides.

**A sched task may state its NAME and leave its priority to be allocated** (issue 1426; RFC-0079 is the
rule that a priority is allocated rather than authored). The example above writes each priority by
hand; the form that does not is a sched task with **no platform sub-table at all**:

```toml
group_tasks = { main = "ctrl" }      # the binding still needs a NAME to reference

[tasks.ctrl]  class = "real_time"    # no [tasks.ctrl.posix], no [tasks.ctrl.zephyr]:
                                     # the priority is ALLOCATED from the contract's rates,
                                     # inside the board's application pool
```

Precedence is per FACT — one sched task's placement for one target RTOS — and has exactly one
implementation, `nros_orchestration_ir::derive::placement_is_unauthored`, which states its four
rules. What matters at this layer: an authored `[tasks.<n>.<rtos>]` always wins and is never
overwritten, but it is REPORTED when it displaces an allocation, so a hand-written number cannot
quietly outrank the rate its own contract declares; a sched task with sub-tables for other boards and not
this one stays a refusal, because that is a mistake rather than a request; and a sched task bound by
several nodes at different ranks gets ONE priority (the most urgent) plus a recorded degradation,
because one sched task is one thread. Whether the allocation should instead SPLIT such a sched task by rank is
phase-459 W3's open question.

### The executor: a `group → sched_context` table, bound at registration
- The entry (deployment) resolves `system.toml`'s `group_tasks` + `[tasks.*]` to a
  `group_name → sched_context` mapping and **seeds it on the executor** before entities register —
  the per-group analog of the phase-272 node-name seed, same seed-by-name pattern as params/identity.
- Each entity registers **carrying its group name**; the executor sets that callback's
  `sched_context_binding` from the group table (falling back to the node default, then
  `SchedContextId(0)`). This extends `apply_node_default_sched` with a per-callback group override.
- **The node-name table (phase-272) is the degenerate case**: a node with no per-entity group is one
  implicit group = the node's default, so the phase-272 node-path keeps working unchanged; sub-node
  splitting is the new capability.

### Uniform across languages
Rust and C/C++ both: create named groups in code, create entities in a group, and let the executor
resolve group→sched_context from the config-seeded table. The Rust path drops its bespoke
per-callback `bind_handle_to_sched_context` loop in favor of the shared table (keeping `run_sched_tasks`
for the *spin* structure); C/C++ gain the group-scoped create + carry the group across the register
FFI. One mechanism, ROS-shaped, portable.

### Precedence
Per callback: explicit group binding (from the seeded group table, via the entity's group) > the
node's default sched (phase-272 node-name table / `NodeBuilder::sched`) > `SchedContextId(0)`.

### Scope boundary — binding vs execution
Unchanged from phase-272: this RFC governs **binding** (which sched-context a callback uses). The
**execution** side — `run_sched_tasks`, per-RTOS task priority (RFC-0016) — is orthogonal and stays.

> **Reconciliation with RFC-0015 Model 1 (2026-07).** RFC-0015 decided the single execution model for
> ALL languages is **Model 1** — one RTOS task per sched task, `active_groups` gating (see its banner). Under
> Model 1 the **sched-task binding is done by gating** (which sched task a callback registers on), NOT by
> `sched_context`. So this RFC's `group → sched_context` table is **re-scoped**: it is no longer the
> C/C++ *sched-task binding* mechanism (phase-274 moves C/C++ onto per-sched-task executors + gating), but remains as
> (a) the single-`Executor`/no-sched-task fallback and (b) an optional **intra-sched-task** fine-scheduling knob
> (sporadic-server / per-callback priority *within* one sched task, RFC-0017). The **group API + config
> from this RFC (phase-273) are the durable surface** Model 1's gating consumes — code-declared groups
> + `system.toml group_tasks`. Net: the *binding* half of sched-task binding is superseded by gating under Model
> 1; the group *declaration + config* half is the permanent user model.

### A node whose groups span sched tasks (ruled 2026-12-18, #7061)

A node may bind its callback groups to more than one sched task (`[[component]] group_tasks = { a = "p0",
b = "p3" }`). Model 1 runs whole nodes per sched task, so no entry road runs such a node with one thread
per task. **The user ruled on 2026-12-18:**

- **The C, C++ and mixed entries keep the single-executor fallback, warned and recorded.** The plan runs on
  ONE executor with the tasks as priority contexts (`Plan::executor_shape()` = `SchedContexts`). No task
  thread is started for the node, and no task preempts another. The entry warns, naming the node and its
  tasks, and records `executor_shape = "sched_contexts"` in `nros_priority_plan.json` (#7060).
- **Under RFC-0151's analysable and safety profiles, the shape stops the build.** The fallback runs the
  node's tasks at one executor's priority, so the per-task priorities the response-time analysis assumes
  are not the ones the image runs. The finding is `rt-profile-split-node` (NROS-0069), a member of the
  analysable profile: an image whose `[lints]` deny `nros::analysable` stops on it, and a safety image stops
  whatever its `[lints]` say. A C++ image this breaks under those profiles is accepted as broken; its
  author splits the node, or binds its groups to one task.
- **Rust `nros::main!` keeps refusing the shape** (`split_node_refusal`, #6664). A sched-task executor
  builds whole nodes, so the node would be registered once per task.

Per-group dispatch across task executors (one node shared across task threads) was not chosen. It stays
the way to honour such a binding on every road, if one is needed later. Each entry road's behaviour has a
test (#7061).

## Alternatives considered

- **Per-node table only (phase-272 as the end state).** Rejected as the *final* design — it can't
  express sub-node sched-task binding the Rust path already supports, and it keeps the manifest coupling. Kept as
  the shipped stepping stone + the degenerate default-group case.
- **Group→sched task in the package manifest (status quo, with a per-node table).** Rejected — non-portable
  (a package hardcodes workspace sched task names) and inverts ROS's structure-vs-deployment split.
- **Manifest lists group names (ids only) + `system.toml` binds sched tasks.** Better than the status quo,
  but still makes the author maintain a group-name list that duplicates what the code already
  declares — the same reason we don't list pub/sub names in a manifest. Rejected in favor of
  code-declared / config-referenced by name.
- **Abstract priority class in the package (`ctrl → realtime`), workspace maps class → sched task.** Keeps
  portable author intent, but adds a second mapping layer. Deferred — revisit if authors want
  portable intent; by-name binding covers the need now.

## Open questions

1. **Concurrency type (follow-up).** rclcpp groups carry MutuallyExclusive/Reentrant. This RFC ships
   name + sched task binding only; the concurrency type + its executor semantics (serialize-within-group)
   are a separate follow-up RFC/phase. The group object reserves room for it.
2. **`group_tasks` key shape.** By `(component, group)` under `[[component]]` (above) vs a flat
   `[group_tasks]` table keyed by `component.group`. Proposed: under `[[component]]` (co-located with
   the node's other deployment config); settle in phase-273. *Answered: under `[[component]]`
   (`packages/core/nros-orchestration-ir/src/lib.rs:708`).*
3. **Default sched task.** Unmapped group → the executor default sched-context (SC 0 / the node default).
   Proposed: yes. *Answered: yes (`test_bind_group_sched_unmapped_group_falls_back_to_node_default`,
   `packages/core/nros-node/src/executor/tests.rs:10418`).*
4. **Namespaced identity.** Group binding keys on `(fully-qualified node name, group name)` to match
   the node-name table's namespaced key. Proposed: yes. *Answered: yes, keyed `(name, namespace,
   group)` (`Executor::bind_group_sched`, `packages/core/nros-node/src/executor/spin.rs:3385-3400`).*

Question 1 is the only one still open. The C++ API already accepts a `CallbackGroupType`, and a
`Reentrant` group's callbacks still run one at a time
(`packages/api/nros-cpp/include/rclcpp/callback_group.hpp:37-39`).

## Cross-references
- RFC-0015 (rtos-orchestration) + RFC-0016 (rtos-scheduling-features) — the sched task/execution model.
- RFC-0046 (launch-authoritative node identity) — the single `node_builder(name)` funnel + the
  code-declares / config-references-by-name pattern.
- RFC-0026 (example-directory-layout) — packages are copy-out portable; the coupling this removes.
- RFC-0032 (entry-codegen-pipeline) — the sched task resolver + entry seed site.
- RFC-0063 (the SystemModel is a build artifact) — amends this RFC: the scheduling dims are authored
  in `system.toml` and never in a committed model.
- RFC-0079 / issue 1426 — an unauthored sched task's priority is allocated (see above).
- #119 (C/C++ sched tasks) + #124 (rclcpp not sched-bound) — resolved by phase-272 (per-node); phase-273
  generalizes to per-group.
- ROS 2 docs — [Using Callback Groups](https://docs.ros.org/en/jazzy/How-To-Guides/Using-callback-groups.html),
  [About Executors](https://docs.ros.org/en/foxy/Concepts/About-Executors.html).

## Changelog
- 2026-12-23 — records the user's ruling of 2026-12-18 (#7061): a node whose callback groups span sched
  tasks keeps the warned, recorded single-executor fallback on the C, C++ and mixed entries, stops the
  build under RFC-0151's analysable and safety profiles, and stays refused on `nros::main!`.
- 2026-11-13 (phase-555 W2 review) — Open questions 2-4 marked answered from the code; back-pointer
  to RFC-0063. No design change.
- 2026-07 (a) — created (Draft): node-name → sched-context table at `node_builder`, per-node binding.
  Delivered by phase-272 (#124 resolved).
- 2026-07 (b) — **revised to per-callback-group binding.** Groups are code-declared, first-class
  (rclcpp/rclrs shape); group→sched task moves out of the package manifest into `system.toml` (by-name,
  like topic QoS overrides), removing the portability coupling; the executor gains a `group →
  sched_context` table bound at registration; the phase-272 node-name table becomes the degenerate
  default-group case. Concurrency type deferred (OQ1). Tracked by phase-273.
- 2026-10 — the manifest `callback_groups` sched task binding, honoured for one release after phase-273,
  is retired: its fallback rung in `collect_callback_groups` is deleted and the key is refused at
  parse (`ComponentMetadata::retired_callback_groups`).
