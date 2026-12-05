# Phase 554 — Per-node lifecycle

**Status (2026-11-12). OPEN: every RFC-0128 question is ruled; no
implementation item has started.** This phase is the work for
[RFC-0128](../design/0128-per-node-lifecycle.md): REP-2002 lifecycle as stock
ROS 2 does it, one machine per managed node under the node's own name. Every
question was ruled on 2026-11-12 ("Take your advice on lifecycle questions",
"Hide the node as default"). Phase B (W1-W9: machines and gating) comes first
and unblocks the lifecycle lab of
[issue 2269](../issues/archived/2269-no-emulator-chapters-for-lab-topics.md). Phase C
(W10-W14) adds the callbacks.

RFC-0128 becomes Stable only after W0's three upstream verifications (W15).
Each item is claimed with a `/claim` comment on its work-item issue before it starts.

Every message an item adds that a user can see names the node, the knob or the
transition, and carries no issue, phase or RFC id (user ruling 2026-11-12).
Ids go in source comments.

**Which CI tier a lifecycle PR runs** (user ruling 2026-11-13, "Go option c
for CI tier for the lifecycle PRs"):

- A PR runs tier 2 itself (`just build-test-fixtures lane=tier2`, then
  `just ci matrix`) when it touches the C or C++ API or FFI, generated code,
  a board crate, or embedded sizing and pools.
- A PR that changes only Rust runtime logic, covered by unit tests and the
  Linux e2e cells, waits for one batch tier-2 run at the end of phase B
  (W1-W9) and another at the end of phase C (W10-W14).
- Each PR body states which rule applied and why.
- Catch-up: W1 (a new error mapped into C and C++) and W2 (new FFI, removed
  C++ symbols) both touched C/C++. One tier-2 pass on main covers both.

---

## Why

The measurement in
[issue 2428](../issues/2428-workspace-lifecycle-is-one-machine-per-image.md)
is a workspace image whose one lifecycle machine was named
`/nros_app`, while `ros2 lifecycle get /sensor_node` said `Node not found` and
the node published from boot in `unconfigured`. The user's direction is
"interface compatibility among nano-ros and stock ROS 2".

## Work items

### W0 — Read the three stock behaviours from upstream source

- **Status:** DONE (2026-11-12, 61aadef9d1). The answers are recorded in RFC-0128's
  "Verification before Stable", against the upstream branch tips named there:

1. rclcpp activates managed entities only through the base
   `LifecycleNode::on_activate`, on both distros.
2. rclc's API is byte-identical on Humble and Jazzy. Its callbacks are
   `int (*)(void)`, and it answers three of the five services.
3. Two `transition_event` messages per transition, three on ERROR.

Gate: none. W3, W6 and W13 read its answers, so it came first.

Read rclcpp and rclc sources on Humble and Jazzy, not memory, for each of the
RFC's verification items:

1. Whether rclcpp activates managed entities by itself, and from which distro.
   nano-ros activates on every distro (Q2); this records where nano-ros does
   more than rclcpp.
2. Upstream `rclc_lifecycle`'s spellings and callback signatures.
3. How many `transition_event` messages one transition publishes.

Acceptance: each answer recorded in RFC-0128's "Verification before Stable",
with the upstream file and tag it was read from.

### Phase B — machines and gating

### W1 — One machine per managed node (D1)

- **Status:** DONE (2026-11-13, 7e8b6315c0).

- **The table.** The executor's lifecycle slot is now a heap table of
  `LifecycleEntry { node, state }`. The `Executor` value holds one `Vec`
  header, which keeps it within issue 0961's size ceiling.
- **Its bound.** The table holds at most `MAX_LIFECYCLE_MACHINES`, which is
  the node table's bound (`NROS_EXECUTOR_MAX_NODES`). That is the same bound
  the lifecycle inbox rings already use, so no new knob was needed.
- **Refusals.** A second registration for the same node is
  `NodeError::LifecycleAlreadyRegistered`, mapped to `RCLC_RET_ALREADY_EXISTS`
  in C and `NROS_CPP_RET_ALREADY_EXISTS` in C++. A full table is
  `NodeTableFull`, whose message names the knob.
- **Accessors.** Per-node `lifecycle_state_machine_on[_mut]` and
  `register_lifecycle_node_on`. The executor-scoped accessors answer for the
  machine on the executor's identity, or for the only machine there is,
  until W3 and W12 move their callers.

- The executor's single `lifecycle` slot becomes a table keyed by `NodeId`.
- Its capacity, `MAX_LIFECYCLE_NODES`, is derived, and is 0 for an image with
  no managed node.
- Registering a node that already has a machine is refused. A full table is
  refused naming the knob.
- The accessors take the node.

Acceptance: unit tests show two machines with independent states. A second
registration of the same node is refused, not replaced, and a table one short
is refused naming the knob.

### W2 — Which nodes are managed (D2, Q1)

- **Status:** DONE (2026-11-13, 6024ca30a9).

- **Which nodes are managed.** `nros_orchestration_ir::overlay::managed_nodes`
  returns them in launch declaration order: every node the resolved model
  marks `lifecycle`, filtered by placement. Each one's autostart is its own
  value, else the image's `[lifecycle] autostart`.
- **Registration.** Every road registers each managed node right after
  building that node:
  - Rust: `apply_lifecycle_node`;
  - C and C++: `nros_cpp_lifecycle_register_node(executor, ns, name, code)`.

  The call is per node, not one call over the list, because a multi-level
  entry builds each node on its own level. Nothing registers on the
  executor's own identity. `apply_lifecycle(u8)` and
  `nros_cpp_lifecycle_autostart` are gone.
- **Self-managed nodes.** A node whose component registered its own machine
  (a C++ `rclcpp_lifecycle::LifecycleNode`) keeps it.
- **A leaf with no model.** ~~Its `lifecycle` manages the first node the
  image built.~~ Withdrawn by the 2026-11-13 ruling; see W2.b.
- **Examples.** The three feature-workspace lifecycle examples now declare
  `<lifecycle_node>`.
- **Acceptance.** Measured on linux/zenoh: the C, C++ and Rust lifecycle
  cells (`workspace_features_e2e`) now assert that `ros2 lifecycle nodes`
  lists exactly `/talker`, and all three pass. A negative control (expecting
  another name) fails with the real list `["/talker"]`.
- **Not yet measured:** the Zephyr native_sim lifecycle cell.

The resolved model's per-node `lifecycle` fact is the one list the entry reads,
on all three roads (`nros::main!`, C codegen, C++ codegen). Its inputs:

- launch `<lifecycle_node>` / `LifecycleNode(...)`;
- a contract's `lifecycle: true`;
- a C++ component deriving from `rclcpp_lifecycle::LifecycleNode`.

A plain component launched as `<lifecycle_node>` is managed, with default
callbacks (Q1).

Acceptance: a workspace with one managed and one unmanaged node registers
exactly one machine, on each road, and the managed node's model row says so.

### W2.b — The code decides which nodes are managed (D2, ruled 2026-11-13)

- **Status:** DONE (2026-11-14, #3775 and this re-scope). Part 1 (the run-time half) and part 2 (the probe field)
  are done. Part 2's readers moved to where they are consumed (re-scoped
  2026-11-14, below).

Two rulings, both 2026-11-13. The first: "Go option c for lifecycle node that
code decides, as in ROS 2". The second, on how the build learns it: "reuse
information the component registration already reports". RFC-0128 D2
records both.

A node is managed when its own code uses the lifecycle API (Rust
`LifecycleComponent`, C `rclc_lifecycle`, C++ `rclcpp_lifecycle::LifecycleNode`)
or when the launch model marks it `<lifecycle_node>`. Every other node stays
plain and publishes at once, with or without a launch file. Nothing is
inferred from build order.

**Part 1: run time (done).**

- `Executor::drive_code_managed_autostart(autostart)` drives every node that
  holds a machine its own code registered, in node-table order. A node with
  no machine is left alone.
- A single-package leaf's `lifecycle` axis (`apply_lifecycle_self_bringup`)
  calls it. W2's "manage the first node built" is removed.
- Unit tests in `nros-node` (`with_no_launch_file_*`) build the plain node
  first, so a build-order rule fails them. A mutation that restores
  "first node" fails both tests.

**Part 2: the probe field.**

- **Done.** The registration observer reports a lifecycle registration, with
  its node. It fires from the CODE-facing registrations
  (`register_lifecycle_services`, `register_lifecycle_services_on`) after the
  machine exists. A launch file's machine (`register_managed_node_on`) is
  not reported, so a plain node that one launch file marks is not stated
  code-managed for every other launch file.
- **Done.** The metadata probe writes it as one per-node field in its
  sidecar, `"lifecycle": true` on the node row (sidecar schema v5), written
  only when observed. Both directions are gated as the other probe facts
  are, end to end through the C++ ABI in `nros-cpp`'s
  `census_lifecycle_tests` (run by `check census-hooks-complete`): the coded node
  carries the field; a plain node and a launch-marked node do not. A
  registration naming no recorded node is refused, not dropped
  (`only_the_node_whose_code_registered_a_machine_is_stated_managed`).
  Mutation-checked: a join that stops marking the node fails the C++ test.
- Sources are not scanned, and no component declares the fact by hand.

**Part 2's readers: moved (re-scoped 2026-11-14).** Reading the sizing and
entry code showed that no reader needs the field yet:

- Sizing already counts a code-managed node per node. The probe records its
  five services and its `transition_event` publisher as ordinary rows, and
  the inventory takes every row. What is wrong is the flat family term
  beside them, which counts once per image: issue 2553. Pricing the family
  per managed node and dropping the double count is **W5**.
- The leaf road gains nothing from the field: code can use the lifecycle API
  only with the `lifecycle-services` feature on, and the leaf's family switch
  already reads that feature.
- The C/C++ entries use `managed_nodes` only to register and drive machines.
  A code-managed node is driven at run time by
  `Executor::drive_code_managed_autostart`, with no set at build time:
  **W7**'s first spin pass. The model road is given no workspace root to
  read sidecars from, and does not need one for this.
- `nros::main!` sizes callback slots per machine from `managed_nodes`. A
  Rust code-managed node needs the Rust `LifecycleComponent` and a Rust probe
  that observes it (the Rust probe opens no executor today): **W10**.

Acceptance (all three roads, on linux/zenoh; the cells run in W9, the Rust
and C ones after W10 and W11):

- A standalone leaf whose node uses the lifecycle API appears in
  `ros2 lifecycle nodes`.
- A standalone plain talker does NOT appear there, and publishes immediately.
- A two-node leaf manages exactly the node that uses the API.
- A launch file that marks a node with plain code `<lifecycle_node>` gets a
  machine with default callbacks (Q1).
- A node whose code uses the API, with no launch mark, takes the image's
  `[lifecycle] autostart` (D6, on W7's first spin pass).

The Rust and C cells need the language API first: Rust `LifecycleComponent`
is W10 and C `rclc_lifecycle` per node is W11. C++ `LifecycleNode` already
registers per node, so its cell can land with part 2.

### W3 — The image announces only its declared nodes (D8)

- **Status:** OPEN. Slices A and B are done; slice C is open.

Each row of RFC-0128's D8 table, as ruled:

- **Dropped:** zenoh's primary node token at session open. **Slice A.** A
  node is announced with its first entity.
- **Moved to the primary node:**
  - the cffi and executor-level `node_id == None` fallbacks. **Slice A.**
    One helper (`Executor::entity_identity`) replaces the seven copies that
    fell back to the executor label, and the typed executor-level service
    follows it. A direct-API image (no declared node) keeps its configured
    name. The cffi fallback is then reached only by such an image.
  - the contract `/diagnostics` reporter. **Slice B.** Armed before any
    node (the monitor tables must precede every entity), it opens on the
    primary node the moment that node registers
    (`Executor::open_on_primary_node`), and a failure fails that
    registration. A zero-node image opens it under its configured name at
    the first spin, a temporary path slice C deletes.
  - remap resolution. **Slice B.** `Executor::resolve_entity_name_on`
    resolves against the node the entity registers on, the same
    `entity_identity` rule it is announced under (nros-c's seven sites and
    the nros-cpp action server).
  - the executor-level lifecycle registration
    (`register_lifecycle_services()`, hand-written images only; a generated
    entry registers per node). **Done (2026-11-22,**
    [issue 2626](../issues/archived/2626-executor-level-lifecycle-on-primary-node.md)**):**
    served on the primary node, keeping the executor-scoped key, and a
    second machine on that node is refused.
- **Dropped:** the node-table spare slot. **Slice B.** The sizing no longer
  adds a slot for the reporter or the lifecycle family; an image with no
  component still holds one for its configured name.
- **rclc** (amended 2026-11-14, user ruling): a node record comes from
  binding (`rclc_executor_node_init`). **Slice A:** an executor with a bound
  node refuses an unbound node's entity at all seven registration sites,
  naming the fix. The unbound path itself is retired in W3.b. An empty name
  is refused (issue 2429, resolved 2026-11-22: `LifecycleNodeUnnamed`).
- **Zero-node direct-API images:** keep their configured name as their one
  node, and are refused at open with no name. Slice C.

Acceptance:

- `ros2 node list` against a workspace image shows exactly its declared nodes
  on zenoh, Cyclone and XRCE, from boot.
- No `/nros_app` and no `//get_state` anywhere.
- `interop_e2e`'s lifecycle example declares its node.

### W3.b — Retire the unbound rclc node path (D8, ruled 2026-11-14)

- **Status:** DONE (2026-11-15, the W3.b PR). Every in-tree caller is bound,
  and the executor refuses an unbound node's entity outright.

The user ruled that the legacy writing (`rclc_node_init_default` with no
`rclc_executor_node_init`) retires. W3 slice A already refuses mixing the
two on one executor. This item migrates every in-tree caller to binding,
then refuses the unbound path outright.

- Migrate the C examples (linux, threadx-linux; the mps2-an385-baremetal
  roles became components in phase-553 W6, which binds them), the
  `cargo-nano-ros` C role templates, the nros-tests C probe bins, the nros-c
  compile and run tests, and the nros-c docs (`getting-started.md`,
  `mainpage.md`).
- Book pages: `background/differences-from-ros2.md`,
  `guide/deploy/log-and-observe.md`, `reference/c-api.md` (handed to the book
  owner).
- Then the executor refuses an unbound node's entity with no bound node
  beside it as well, and the refusal names `rclc_executor_node_init`.

Sweep: `git grep -l "rclc_node_init_default\|rclc_node_init_with_options"
-- '*.c' '*.h' '*.cpp' '*.md' '*.jinja'`, minus files that also call
`rclc_executor_node_init`.

Acceptance: the sweep finds no unbound caller outside the nros-c headers and
this item's own negative test, and `just check c` is green.

### W4 — zenoh: one shared lifecycle queryable and a dispatcher (D7)

Owner: nros 139 (2026-11-24).

- **Status:** DONE (2026-12-02; code in #4811, acceptance measured below). Ruled
  2026-11-24 (user): one queryable per managed NODE, not per image; RFC-0128 D7
  is amended with the reason. The steps:

Inside the zenoh backend, with no vtable or ABI change (manager, 2026-11-24):
nros-node keeps five ordinary servers per managed node, and Cyclone and XRCE
are untouched by construction.

- [x] A reply goes out on its own query's key (the shim reads it from the
  clone in the reply slot), so one queryable can serve several service keys.
- [x] A service's request header and its zenoh queryable stop sharing one
  index: each header records the queryable it is served by. The header
  table is the queryables plus the attached servers
  (`ZPICO_LIFECYCLE_ATTACHED_SERVERS`, emitted beside `ZPICO_MAX_QUERYABLES`).
  The attached servers' rings are in the builtin table.
- [x] The node's lifecycle group: the first of its five lifecycle servers
  declares the node's queryable, the other four attach to it (each keeping its
  own token and ring), and the queryable routes a request by the service in its
  key. Attaching is deterministic, and refuses loudly on a node mismatch or a
  sixth service; there is no fallback to five queryables.
- [x] ~~`transition_event` as a put.~~ Ruled out 2026-11-24 (user, option
  c): the put needs the full data key at publish time, and every way to keep
  it costs about as much as the 168 B publisher slot it would save. It stays
  an ordinary publisher; RFC-0128 D7 is amended with the numbers, and
  issue 2956 revisits it.
- [x] The counts state 1 queryable per managed node and still 5 servers
  (tokens, headers, rings): `infra::ZENOH_LIFECYCLE_QUERYABLES` and
  `infra_zenoh_queryables_with` in the sizing descriptor, the zenoh build's
  queryable default and floor, and the CLI inventory's `MAX_QUERYABLES`
  (its liveliness pool still counts every server). The run-time check is
  `nros-rmw-zenoh`'s `lifecycle_group` test (in the `required-features-tests`
  lane): two managed nodes make the session declare exactly the derived number
  of queryables, read through the new `zpico_queryables_declared`.

Each step's acceptance includes stock `ros2 lifecycle` and `ros2 service list`
against a two-managed-node image.

- One queryable per managed node, on
  `<dom>/<ns>/<node>/*/lifecycle_msgs::srv::dds_::$*/*` (amended from "per
  image", which no zenoh key can express without matching other images'
  nodes).
- A dispatcher routes each request to a machine by the node and the service in
  the request key.
- Its inbox is sized for lifecycle requests.
- `get_available_states`, `get_available_transitions` and
  `get_transition_graph` are built on demand from const tables.
- Each managed node keeps its own liveliness tokens: five services, plus the
  `transition_event` topic.
- `transition_event` stays an ordinary publisher per managed node (ruled
  2026-11-24, option c; was "an on-demand put, not a held publisher", which
  would save 168 B per node and cost about as much to keep the key).

Acceptance:

- With three managed nodes, `ros2 service list -t` and `ros2 topic list -t`
  show per node exactly what an rclcpp `LifecycleNode` shows.
- `ros2 lifecycle nodes/get/set/list` behave as in W9.
- The image declares one lifecycle queryable per managed node, read from the
  shim's count.

Measured 2026-12-02, host 139, at 18bc9cf47c (main 10c28f9d5a plus this branch): a scratch
Linux zenoh image of features' `c_lifecycle_talker_pkg` with three
`<lifecycle_node>`s (`/lc_one`, `/lc_two`, `/lc_three`, built with
`RCLC_C_COMPONENT_MAX_INSTANCES=3`), beside stock rclcpp `lifecycle_talker`
(`/lc_talker`, the `lifecycle` demo package, Humble) on one `rmw_zenohd`:

- `ros2 node list` and `ros2 lifecycle nodes` both list exactly the four
  nodes; `ros2 lifecycle get` answers `active [3]` for each of the three
  (`[lifecycle] autostart = "active"`) and `unconfigured [1]` for the rclcpp
  node.
- `ros2 service list -t`, each node's rows with its name replaced: all three
  nano-ros nodes are IDENTICAL to `/lc_talker`, 11 services with the same
  types (the five lifecycle services, including `get_transition_graph` typed
  `GetAvailableTransitions` as rclcpp types it, and the six parameter
  services).
- `ros2 topic list -t`: each node has exactly `/<node>/transition_event
  [lifecycle_msgs/msg/TransitionEvent]`, as `/lc_talker` does.
- `ros2 lifecycle set/list` on two managed nodes, and the comparison with
  `lifecycle_talker` in every primary state, are
  `packages/testing/nros-tests/tests/lifecycle_pair_interop.rs` (W9); the declared-vs-derived queryable
  count is `nros-rmw-zenoh`'s `lifecycle_group` test.

The image also logged issue 3041's `/parameter_events ... were not
published` once at boot (3 events, one per node).

### W5 — DDS backends and the derived pools (D7)

Owner: nros 139 (2026-11-24).

- **Status:** OPEN. Done: the lifecycle servers' buffers are sized for their
  messages, 1,744 B per machine where they were 40,960, and the heap floor
  prices that ([issue 2919](../issues/archived/2919-zephyr-xrce-heap-ignores-managed-node-count.md),
  resolved: two managed nodes on Zephyr XRCE boot on the derived heap). The
  Zephyr one-machine base is re-measured at 132 KiB, and a stated heap below
  what the services themselves allocate is refused at configure
  ([issue 2953](../issues/archived/2953-lifecycle-heap-arms-priced-old-buffers.md),
  resolved). The `ZENOH_MAX_QUERYABLES` help is corrected (both families
  counted, the lifecycle one per managed node). Still open below: the double
  count (owner: nros 175, 2026-11-24).

- **Cyclone and XRCE:** each managed node gets its own five service reader and
  writer pairs and its `transition_event` writer (cost accepted, ruled
  2026-11-12).
- **Derived pools.** Every count of the lifecycle family becomes per managed
  node: `InfraServices`, `nros_sizing_descriptor::infra`, `nros-zpico-build`'s
  runner, `executor_sizing`, and the inbox rings. On zenoh that is 1 queryable
  per image and 6 tokens per node; on DDS it is the entities per node.
- The `ZENOH_MAX_QUERYABLES` help text in `knobs.toml` is corrected.
- From W2.b's readers: price the family per managed node, from the model's
  managed set, and do not add it again for a node whose rows the probe
  already carries (it counts those twice today). Issue 2553 was the
  under-size: launch-marked nodes, which have no probe rows, were priced once
  per image. **Landed 2026-11-19:** `InfraServices`,
  `nros_sizing_descriptor::infra`, the zenoh runner and XRCE now price one
  machine per managed node (`[image] lifecycle_nodes`). The double count is
  still open.

Acceptance:

- The sizing descriptor of an image with N managed nodes states those counts.
- An image with no managed node states zero for the family.
- Images derived to the stated pool sizes boot with no pool-full refusal.

### W6 — Managed publishers follow the node's state (D3, Q2)

- **Status:** OPEN (landed in code 2026-11-23 in Rust, C and C++, d09f1cead9); acceptance waits on
  W9's cell. Gate: W0 item 1 for the book's wording only, not for the
  behaviour.
- **Issue:** [issue 2428](../issues/2428-workspace-lifecycle-is-one-machine-per-image.md)

- Every publisher a managed node creates is activated when the node enters
  `active` and deactivated when it leaves, on every distro (Q2).
- While inactive, `publish` sends nothing and returns success, logging once.
- Subscriptions, services, timers and clients are not gated.

How it is built: one `PublishGate` byte per node record (the node table is
carved from the executor's backing, so it never moves), written by the
node's machine in `trigger_transition`, the one place a state changes. The
gate opens BEFORE `on_activate` runs, so a publish inside the callback goes
out (W7's acceptance needs that), and is set to "state is active" after
every transition, so a failed activation closes it again. Every publisher
created on a node holds a `PublisherGate` taken at creation, so one made
before its node became managed (the component road) still follows it. Rust,
C (`rcl_publisher_t::_gate`) and C++ (`CppPublisher`, storage
`NROS_CPP_PUBLISHER_STORAGE_SIZE`) hold the same type. `/rosout`,
`transition_event`, `parameter_events` and diagnostics are not gated.

Measured: nros-node's `managed_publishers` tests (silent while unconfigured
and inactive, `on_activate`'s publish sent, stops at deactivate, resumes at
the next activate, a failed activation stays silent, a plain node's
publisher never gated), which fail with the gate forced open. C and C++ are
compile- and clippy-checked only: no lane runs a C or C++ image with a
managed node yet, which is what W9's cells add.

Closed since (2026-11-23, with W9's cells):

- The C++ header's own `rclcpp_lifecycle::LifecyclePublisher` flag was
  flipped only after the activate callback SUCCEEDED, so a publish inside
  `on_activate` was dropped although the runtime gate was open. The
  trampoline now activates the entities first, and rolls them back if the
  hook fails ([issue 2857](../issues/archived/2857-cpp-lifecycle-publisher-drops-publish-in-on-activate.md)).
- The C and C++ change-state, get-state and register shims read the
  executor-scoped machine. With several managed nodes they found NONE and
  refused (`NOT_INIT`); they did not reach a wrong one, as this line used to
  say. Node-scoped calls now reach each node's own machine
  ([issue 2858](../issues/archived/2858-c-cpp-lifecycle-shims-read-executor-scoped-machine.md)).

Acceptance: W9's silent-until-active cell. The book's
[Run managed nodes](../../book/src/guide/deploy/run-managed-nodes.md) page
follows this item: "Publishers do not follow the node's state" leaves "What
a managed node does not do yet", and the page says publishers send only
while `active`. That is the rest of
[issue 2428](../issues/2428-workspace-lifecycle-is-one-machine-per-image.md)
(narrowed to this item on 2026-11-22).

### W7 — Per-node `autostart` on the first spin pass (D6)

- **Status:** OPEN.

- Each managed node takes its own `lifecycle_autostart`, defaulting to the
  image's `[lifecycle] autostart`.
- Its transitions run on the executor's first spin pass, in launch
  declaration order, never before the spin loop (ruled 2026-11-12).
- From W2.b's readers: a node whose own code made it managed, with no launch
  mark, takes the image's `[lifecycle] autostart` on the same pass, through
  `Executor::drive_code_managed_autostart`. The entry needs no build-time
  set for it.
- `reduce_lifecycle_autostart`'s one-value rule (phase-486 W0) is retired.

Acceptance:

- Two managed nodes with `autostart` `active` and `none` boot to `active` and
  `unconfigured` respectively.
- A publish in `on_activate` reaches a host subscriber, which shows the
  transport was live.

### W8 — The book's lifecycle chapter

- **Status:** OPEN (partly done 2026-11-20, 0ac2c973b3). The page landed as the user-guide page
  `guide/deploy/run-managed-nodes.md`, written only to what is built: one
  machine per managed node (W1), the three ways a node becomes managed (W2,
  W2.b), the image's one `autostart` value and its refusal, and the bound C
  node (W3.b). It states that publishers do not follow the node's state (W6)
  and that there is no per-node `autostart` (W7), with no dates.

It is prose and file blocks only. The book refuses a shell step with no probe
fence, and no lane runs `nros run` and `ros2 lifecycle` against such an image
yet, so the build-and-run step and the `ros2 lifecycle` verbs are described,
not given as commands. W9's acceptance cells give them a probe lane; whoever
builds W9 adds the commands, fenced to it, with their output blocks. Still to
come besides: the per-node zenoh and DDS cost from W9's measurement, and the
rclcpp comparison of W0 item 1 once W6 makes it a difference. W6 and W7 each
update the page when they land.

The user-guide chapter states:

- managed nodes;
- `autostart`;
- publisher gating;
- the zenoh and DDS cost per node, from W9's measurement;
- where nano-ros activates publishers and rclcpp does not (W0 item 1).

It unblocks issue 2269's lab text.

Acceptance: the chapter's `ros2 lifecycle` blocks are taken from a W9 run, not
written by hand.

### W9 — Phase B acceptance cells and the RAM measurement (D9)

- **Status:** OPEN (in progress). Landed 2026-11-23: the two-managed-node and
  silent-until-active cells on zenoh, in C and C++ (`lifecycle_pair_interop`,
  rows `native-lifecycle-pair-{c,cpp}-zenoh`, over
  `examples/linux/{c,cpp}/lifecycle-pair`). Both are green, and each has a
  negative control: with the C++ entities activated after `on_activate`, the
  `activated` publish never arrives (issue 2857); with the C++ callbacks bound
  through the executor-scoped calls, the second node's `on_configure` never runs
  (issue 2858). C got the node-scoped family the second node needs
  (`rclc_node_register_lifecycle_services`, `rclc_node_lifecycle_*`).

Landed 2026-11-24:

- The pair cells on Cyclone and XRCE, in C and C++ (rows
  `native-lifecycle-pair-{c,cpp}-{cyclonedds,xrce}`). All six cells are green.
- A parity case comparing `ros2 lifecycle list` in each primary state, and a
  refused `set`, against stock `lifecycle_talker`
  (`lifecycle_cli_answers_as_stock_lifecycle_talker`). It found that a
  transition advertised its final primary state as its goal, where stock names
  the transition state
  ([issue 2903](../issues/archived/2903-lifecycle-transitions-advertise-final-goal-state.md),
  fixed).
- `workspace-zephyr-rs-lifecycle`'s exact state assertion.

The XRCE images stated their service-server slots by hand, because managed
nodes made in `main` were invisible to the derivation. They now declare
`[lifecycle] managed_nodes`
([issue 2904](../issues/archived/2904-lifecycle-pair-xrce-service-slots.md),
fixed). The
XRCE cells also exposed examples that ended their `NROS_SPIN_MS` budget early
([issue 2910](../issues/archived/2910-example-spin-budget-counts-iterations.md),
fixed).

Landed 2026-11-27: the embedded silent-until-active cell, on FreeRTOS QEMU
over zenoh, in C, C++ and Rust (`packages/testing/nros-tests/tests/freertos_lifecycle_e2e.rs`, rows
`freertos-{c,cpp,rust}-lifecycle-mps2`). Each image boots one managed talker
unconfigured. A native nano-ros lifecycle client (`bins/lifecycle-driver`)
drives it, so the cell needs no ROS 2 install and runs in the tier lanes.
With the publisher gate forced open, it goes red.

Still open: the RAM measurement and the book's run step. The Zephyr cell's
silence-until-active assertion waits on W7 (per-node `autostart`).

**The cells** are `interop::CELLS` rows, zenoh first and then every RMW the
interop matrix carries. The C zenoh row is `native-lifecycle-c-zenoh`, on
`examples/linux/c/lifecycle-node`
([issue 2828](../issues/archived/2828-c-lifecycle-ros2-interop-cell.md)); its
Cyclone row is still to add. Each runs the same `ros2 lifecycle` commands against
stock rclcpp's demo `lifecycle_talker` on the host and against the image, and
compares:

- `nodes` (exactly the managed nodes);
- `get` after each transition;
- `list` in each primary state;
- `set`, for legal and illegal transitions;
- `ros2 node list` (exactly the declared nodes);
- two managed nodes with independent states;
- **silent until active:** with `autostart = "none"`, nothing is published
  until `activate`; publishing stops at `deactivate` and resumes at the next
  `activate`.

`workspace-zephyr-rs-lifecycle` gains the silence assertion.

**The RAM measurement:** `just mem-report` on the smallest supported board,
comparing an image with N managed nodes against one with N+1, for zenoh,
Cyclone and XRCE. The numbers are written into RFC-0128 D7 and the W8 chapter.

Acceptance:

- Every cell is green in its lane.
- The per-node RAM delta is recorded for each backend, on the named board,
  with the commit it was measured on.
- The book page `guide/deploy/run-managed-nodes.md` (W8) gains its run step
  and `ros2 lifecycle` commands as shell steps fenced to these cells' probe
  lane, with output blocks taken from the run. It has none today because no
  lane ran them.

### Phase C — callbacks

### W10 — Rust `LifecycleComponent` (D4)

- **Status:** OPEN.

- A trait beside `Component`, with rclcpp's defaults: Success, and Failure for
  `on_error`.
- Each method takes the previous state and a `TransitionCtx` giving the node,
  its publishers and its parameters.
- The state is readable from the context.
- A component implementing it is managed (the D2 input).
- From W2.b's readers: the Rust probe must observe it (the lifecycle
  registration observer, as C++ does), and `nros::main!`'s per-machine
  callback slots must count code-managed nodes too, not only
  `managed_nodes`.

Acceptance: a Rust workspace component's `on_configure` creates its publisher
and `on_activate` logs. Returning FAILURE keeps the node in its state, and
both are observable from the host.

### W11 — C: upstream `rclc_lifecycle` (D4)

- **Status:** OPEN. Gate: W0 item 2.

- The per-node API with upstream's spellings and signatures.
- A C component calls it from its configure function on its own node.
- `rclc_executor_register_lifecycle_services` and its two siblings retire.

Acceptance: the same behaviour as W10 for a C component, and an rclc program
written against upstream's header compiles unchanged.

### W12 — C++: `LifecycleNode` bound per node (D4)

- **Status:** OPEN.

- `rclcpp_lifecycle::LifecycleNode::start()` registers its own node's machine,
  which adds a table entry.
- Every publisher it creates is a `LifecyclePublisher`.

Acceptance: two `LifecycleNode`s on one executor have independent states, and
the W10 behaviour holds in C++.

### W13 — State-machine conformance (D5)

- **Status:** OPEN. Gate: W0 item 3.

- **Automatic error processing:** a callback returning ERROR runs `on_error`
  at once. Its SUCCESS goes to `unconfigured` and its FAILURE to `finalized`.
- **Transition states** (10-15) are visible inside callbacks.
- **`transition_event`** carries what rclcpp publishes for the same
  transition.

Acceptance: unit tests per rule. A cell drives a callback that returns ERROR
and compares the observed states and `transition_event` messages against
rclcpp.

### W14 — Phase C cells per language

- **Status:** OPEN.

W9's cells in Rust, C and C++, plus callbacks returning SUCCESS, FAILURE and
ERROR.

Acceptance: every cell is green in its lane.

### W15 — RFC-0128 Stable

- **Status:** OPEN. Gate: W0, and W1-W14 done.

- RFC-0128 flips to Stable, with W0's answers recorded.
- ARCHITECTURE.md is updated.
- RFC-0036's divergence line is narrowed.
- Issue 2428 is archived as resolved (issue 2429 was, 2026-11-22).

Acceptance: the RFC status and ARCHITECTURE change land in one commit, and
both issues are archived.

## Known issues found on the way

- [Issue 2518](../issues/archived/2518-census-entities-attach-to-last-opened-node.md) (resolved 2026-11-19):
  the metadata census records each entity on the node opened last, not on
  the node that owns it. Seen while writing W2.b's census test. W5's
  per-node lifecycle sizing reads the census per node, so it needs this
  fixed or ruled out first.
