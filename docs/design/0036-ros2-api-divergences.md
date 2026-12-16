---
rfc: 0036
title: "Divergences from the ROS 2 standard client APIs (rclrs / rclcpp / rclc)"
status: Draft
area: runtime-api
since: 2026-06
last-reviewed: 2026-11-14
implements-tracked-by: [phase-379, phase-381, phase-556]
supersedes: []
superseded-by: null
---

> **Amended by phase-483 (2026-10-10).** C++ user names live in `rclcpp::` / `rclcpp_action::` / `rclcpp_lifecycle::` (no `nros::`), and Rust's node is `nros::Node` with rclrs's methods. Rows below that name `nros::` C++ types or the Rust component trait as `nros::Node` describe the earlier surface.

> **Amended by [RFC-0128](0128-per-node-lifecycle.md) (2026-11).** The "no lifecycle-node graph" row narrows to two differences once [phase-554](../roadmap/phase-554-per-node-lifecycle.md) lands: no CREATE/DESTROY, and single-threaded transitions. A managed node has its own REP-2002 state machine, served under its own name (RFC-0128 D5).

# RFC-0036 — Divergences from the ROS 2 standard client APIs

## Summary

nano-ros deliberately mirrors the ROS 2 client libraries — Rust ≈ rclrs 0.7.0
(settled 2026-08-25; the recorded surface is the `v0.7.0` release tag),
C ≈ rclc, C++ ≈ rclcpp — so a ROS 2 developer can read and write nano-ros code.
But `no_std` / embedded / no-allocator / no-exceptions constraints force a set of
**deliberate divergences**. Today they are scattered across RFC-0018/0021/0022/
0002 and prose notes, with no single reference — and stale notes have twice
mislabelled the Rust error (`RclrsError`, then `NanoRosError`; it is
`NodeError`). This RFC is the
**one authoritative catalog** of what differs, why, and what a porting user must
adjust. It is a reference, not a new decision: each row points to the RFC that
owns the decision.

## Motivation / problem

- A user evaluating or porting to nano-ros needs one place that answers "how is
  this different from the ROS 2 API I know?" Scattered notes don't serve that.
- The divergences are load-bearing API contracts; an authoritative list keeps
  future RFCs from silently re-diverging or accidentally converging.

## Design

Each divergence: **what ROS 2 does → what nano-ros does → why → owner**.

### Type system

| ROS 2 | nano-ros | why | owner |
|---|---|---|---|
| `std::vector<T>` / `rosidl_runtime_rs::Sequence<T>` (unbounded) | `heapless::Vec<T, N>` (owned), `alloc::Vec<T>` / `nros::HeapSequence<T>` (heap), `&'a [T]` (borrowed) — per-field via `nros-codegen.toml` | no implicit heap on MCU; capacity is a local choice (invisible on CDR wire) | RFC-0033 |
| `std::string` / `rosidl_runtime_rs::String` | `heapless::String<N>` / `nros::HeapString` / `&'a str` | same | RFC-0033 |
| computed type hash (Iron+) | `TYPE_HASH = "TypeHashNotSupported"` (Humble baseline) | Humble predates type hashing; Iron deferred | — |

### Errors

| ROS 2 | nano-ros | why | owner |
|---|---|---|---|
| rclcpp throws `std::exception` subclasses | C++ returns `nros::Result` + `NROS_TRY(expr)` early-return macro | `-fno-exceptions` on Zephyr/FreeRTOS/bare-metal | RFC-0018 |
| rclcpp returns `T` **and** throws — e.g. `ClientBase::service_is_ready() -> bool`, `Subscription::take() -> bool` | C++ returns **`nros::ResultOf<T>`**; Rust returns `Result<T, E>`; C keeps rcl's literal shape, `nros_ret_t f(args…, T *out)` | The row above covers the `void`-returning case. Where rclcpp returns a VALUE and throws, collapsing to the bare value loses the error channel entirely — we have no exceptions to move it to. **Upstream `rcl` already separates the two** and says so: `rcl_service_server_is_available` returns `RCL_RET_OK` "if the check was made successfully (**regardless of the service readiness**)" (`rcl/graph.h:829`). So this is not a divergence from rcl — it is a divergence from rclcpp's *exception-dependent* collapse, and it restores rcl's shape. `ResultOf<T>` (`Expected<T>` until phase-427 W8, which renamed it and kept the old spelling as a `[[deprecated]]` shim for one release) is ungated, stores inline and allocates nothing. **Amended 2026-12-17 (GitHub #6953): this row cannot apply where the value is a `bool` that ported code reads in a condition.** `if (!client->service_is_ready())` compiled against a `ResultOf<bool>` and tested whether the PROBE succeeded, so a successful "no server" read as ready. Two rules replace it there. The upstream name returns upstream's `bool`, with an error reading as the safe answer (`service_is_ready()`: not ready), and the tri-state moves to another name (`probe_service_is_ready()`). `ResultOf<bool>` itself has no bool conversion, so no other `ResultOf<bool>` can be read that way. Phase-379 W6 | RFC-0018, phase-379 W6 |
| rclrs `RclrsError` — source-chained, carries an owned `RclErrorMsg` copied out of rcl's thread-local error state, implements `std::error::Error` | Rust **`nros::NodeError`**, a flat enum. Its most common variant is `NodeError::Transport(TransportError)`, so handling one means naming both; the facade exports the two together and the prelude carries them. No numeric code and no message — those two types are the whole vocabulary | `no_std`: no per-thread formatted-message buffer on a target whose task stack is measured in kilobytes, and no allocation for a source chain. `NodeError` does implement `core::error::Error` (phase-359), so `dyn Error` works on embedded | `nros-node/src/executor/types.rs` (`NodeError`), `nros-rmw` (`TransportError`) |
| `rcl_ret_t` int | C `nros_ret_t` enum (`NROS_RET_OK=0`, `-1 … -16`); RMW layer `rmw_ret_t` (`0 … -18`) | explicit numeric ABI. Note it is **our own** numeric space, not `rcl_ret_t`'s values — and it exists only at the C/C++ ABI. The Rust API matches an enum and has no numeric code at all | RFC-0035 (rmw) |

> **Naming note — third correction, and the last one this row should need.**
> This RFC first called the Rust error `RclrsError`; a 2026-06 note corrected
> that to `NanoRosError`. **The correction was also wrong**, in the way that
> mattered more: `NanoRosError` was a phase-16 rclrs-shaped error
> (`{ code: RclReturnCode, context, nested }`) that the `nros` facade never
> exported and no API ever returned. Phase 84.D1 had already settled `NodeError`
> as "the single user-facing error in every `nros-node` return signature" and
> deferred folding `NanoRosError` into it; the fold never happened, and the RFC
> kept documenting the type that lost. Issue 0783 deleted `NanoRosError`,
> `RclReturnCode`, `ErrorContext`, `NestedError`, `NanoRosErrorFilter`,
> `TakeFailedAsNone` and `ServiceResult` from `nros-core` rather than export
> them — a type a user can name but never receive is the same defect one step
> further along. The row above now names types `scripts/api-parity.py` extracts
> from the facade, which is why the next drift will be caught by a run rather
> than by a reader.

### Domain ID

- ROS 2: `ROS_DOMAIN_ID` read from the environment at runtime, everywhere.
- nano-ros: **stated in `system.toml`** (`[system]` / `[image.<id>] domain_id`)
  and baked into every image; on a process with an environment (a Linux
  process, a NuttX one, `freertos-posix`) `ROS_DOMAIN_ID` overrides it at run
  time, with a warning when the two differ. An embedded image (FreeRTOS,
  ThreadX on a target, Zephyr including `native_sim`, bare metal) has no
  process environment, so a runtime `ROS_DOMAIN_ID` does **not** reach it;
  `nros build` notes a set variable for such an image instead.
- Why: embedded targets have no runtime environment; the domain must be
  linked in. See "Environment variables" below.

### Environment variables

RFC-0140 Part B. Each variable is an `env` row of the configuration registry,
read through `nros-env`; the book's configuration reference lists every row.

| ROS 2 | nano-ros | why | owner |
| --- | --- | --- | --- |
| Discovery range: Humble reads `ROS_LOCALHOST_ONLY`; Jazzy deprecates it for `ROS_AUTOMATIC_DISCOVERY_RANGE` plus `ROS_STATIC_PEERS` | all three IGNORED with a notice naming the middleware file; a value that is stock ROS 2's own default (`ROS_LOCALHOST_ONLY=0`, `ROS_AUTOMATIC_DISCOVERY_RANGE=SUBNET`) is silent | discovery scope is middleware wiring (RFC-0109); a half-isolated pair finds nothing, measured (issue 1009) | RFC-0140 D9, D12; phase-581 W14 |
| `RMW_IMPLEMENTATION` loads an RMW library by name | IGNORED as a selector: an image links its backends at build time and `NROS_RMW` picks among them; noticed only when the library it names maps to a backend other than the image's | no dynamic loading on a target that links its backend in | RFC-0140 D9, D12; phase-581 W14 |
| `ROS_DOMAIN_ID` read everywhere | RESPECTED where the process has an environment, over the stated `domain_id`, with a warning on a mismatch; an embedded image uses the stated value and the build notes the variable | see "Domain ID" | RFC-0140 D8, D10; phase-581 W12, W15 |
| rcutils reads `RCUTILS_COLORIZED_OUTPUT`, `RCUTILS_CONSOLE_OUTPUT_FORMAT`, `RCUTILS_LOGGING_USE_STDOUT`, `RCUTILS_LOGGING_BUFFERED_STREAM` and writes log files under `ROS_LOG_DIR` / `ROS_HOME` | the first two RESPECTED by the Linux console sink (rcutils' tokens); the other two and `ROS_LOG_DIR` / `ROS_HOME` IGNORED with a notice; no log file is written | one sink per board, and no filesystem on most targets | RFC-0140 D9, D12; phase-581 W14 |
| SROS2 enforces `ROS_SECURITY_ENABLE=true` with `ROS_SECURITY_STRATEGY=Enforce` | REFUSED: the process stops rather than run unsecured; the other `ROS_SECURITY_*` variables are IGNORED with a notice | no SROS2; running unsecured while the operator believes otherwise is the one unsafe ignore | RFC-0140 D9, D12; phase-581 W14 |
| No precedence question: a variable is the only source | env over the `system.toml` statement over the built-in default, and a warning naming both when the environment overrides a stated value | nano-ros has a statement rung ROS 2 does not; the warning is how a ROS user sees it existed | RFC-0140 D8, D12; phase-581 W10, W12 |

### Naming / namespacing

- `nros::` not `rclcpp::`; `nros_*` C fns not `rcl_*`/`rclc_*`; `CONFIG_NROS_*`
  build config. Signals the embedded variant while mirroring the surface.
- Topic key conventions (`rt/`, `rq/`, `rr/`) preserved for rmw_zenoh
  interop; `QoSProfile.avoid_ros_namespace_conventions` toggles them.

### Execution & blocking model

| ROS 2 | nano-ros | why | owner |
|---|---|---|---|
| `rclcpp::spin` with multiple executors / spinner threads | **one `Executor` per RTOS task**, shared by all nodes in that sched task; FIFO callback dispatch | avoid OS priority-slot starvation; mixed-criticality via priority sched tasks | RFC-0002, RFC-0015 |
| blocking `client->async_send_request(...).get()` internally drives the loop | non-blocking `Promise<T>`; **every blocking helper takes the executor and drives it** (`promise.wait(&mut executor, timeout)`) | single source of I/O; reentrancy-safe; reliable RTOS timeouts | RFC-0021 |
| action client `wait_for_result()` blocks | spin-driven `Promise` poll/`wait(&mut executor)` | same; no deadlock on single-threaded transports | RFC-0021 |
| `rclcpp::Node` shared via `std::shared_ptr<Node>` (`Arc<Node>` in rclrs) | `&mut Executor` + short-lived `NodeCtx<'_>`; **no `Arc<Node>`**; entities owned, outlive the handle | zero allocation; two live node handles = borrow error by construction | RFC-0022 |

### Graph interfaces a node has by default

Stated once, as a systematic rule: a stock rclcpp or rclpy node serves the
six parameter services, publishes `/rosout` and `/parameter_events`, and
declares `use_sim_time`; an rclcpp node also subscribes to
`/parameter_events` (its `TimeSource`, to follow `use_sim_time`), and an
rclpy node does not. By the user's ruling of 2026-11-13
([phase-556](../roadmap/phase-556-ros2-compat-audit.md) W13), a nano-ros node
has the same graph interfaces by default, on every board, with their pools
sized from the image's derived counts. The divergence is the switch: an image
that cannot afford them turns them off with `node_interfaces = "none"` in its
`system.toml` (`[system]`, `[image_defaults]` or `[image.<id>]`, the most
specific table winning). The switch is per image; the one per-node opt-out
is `/parameter_events` (rclc's `notify_changed_over_dds = false`,
`Node::disable_parameter_events` in Rust; RFC-0105 D8).

This is the ruled design, and the default is flipped in phase-556 W13 step
3. Before it, an image got these interfaces only by asking
(`node_interfaces = "stock"`, or the `param_services`, `rosout` and
`sim_time` features), which is the state
[RFC-0060](0060-launch-toolchain-three-layers.md) (section "What failed the
test") records as "nano-ros defaults them off". Where the interfaces live in
the system model, and which layer decides them, stays RFC-0060's.

What still diverges, by name:

| ROS 2 | nano-ros | why | owner |
|---|---|---|---|
| `/rosout`: one publisher per node, RELIABLE, TRANSIENT_LOCAL, KEEP_LAST(1000), 10 s lifespan | VOLATILE, KEEP_LAST(queue depth), RELIABLE, 10 s lifespan, one publisher per node (owned by the executor since phase-556 W13); `rclc_rosout_qos_default()` gives upstream's TRANSIENT_LOCAL profile on a target that has budgeted for it | a transient-local writer retains history: on zenoh one retention slot plus one queryable, out of 8 on an embedded build. A tool that subscribes after boot misses the boot records; `ros2 topic echo /rosout` still matches | phase-556 W13 (step 2 moves `/rosout` to one writer per node) |
| every rclcpp node subscribes to `/parameter_events`, to follow `use_sim_time` (an rclpy node does not) | no subscription | not needed: a set of `use_sim_time` is acted on where the parameter service applies it, so there is no event to follow | phase-556 W11 (decided) |
| `use_sim_time` declared (bool, default false) on every node; true subscribes `/clock` per node | declared on every node that serves parameters (the `sim_time` feature, in the stock set); true subscribes `/clock` once per executor, and the image's ROS time follows it | the simulated clock is one per image (`nros_core::Clock`), so one subscription serves every node; it is reserved in the pools whenever the feature is built in, because the set can arrive at any time | [issue 2483](../issues/archived/2483-use-sim-time-not-declared.md), phase-556 W11 |
| a refused `SetParameters` result's reason, which rclcpp and rclpy word differently | rclcpp's wording, measured against a Humble rclcpp node, for every refusal the parameter services give: an undeclared name, a read-only parameter, a value of the wrong type, a delete of a statically typed parameter, a value out of range or off its step. A reason that names a long parameter gives way to a fixed one when the reply buffer has no room for it. A refused `SetParametersAtomically` carries one fixed reason, not the refused parameter's | rclcpp by user ruling (2026-11-19); the reply buffer is priced at the fixed reasons' length; no `ros2 param` verb sends the atomic set | [issue 2484](../issues/archived/2484-param-service-undeclared-replies.md), [issue 2731](../issues/archived/2731-param-set-undeclared-reason.md) (both resolved), phase-556 W12 and W2 |
| every node has them | the PX4 example images declare `node_interfaces = "none"` once the default flips (the Pico W did too, until issue 2772) | the opt-out the ruling names, where the backend does not afford them | phase-556 W13 step 3 |

No longer a divergence: `/parameter_events` has one publisher per node, as
stock, since phase-556 W14
([issue 2493](../issues/archived/2493-parameter-events-one-writer-per-executor.md),
resolved). It was one per executor, announced under the first node. On zenoh
the nodes' writers share one data key expression, each with its own publisher
liveliness token and gid; on DDS each node has an ordinary writer.

### Reduced / omitted surface

- **No exceptions, no RTTI, no STL** in C++ (`-fno-exceptions -fno-rtti`,
  freestanding). `const char*` not `std::string`; plain fn-ptr + `void* ctx`
  callbacks not `std::function`; value types not `shared_ptr`. (RFC-0018.)
- **QoS subset** — history/reliability/durability/liveliness/deadline/lifespan
  supported; selected at compile time; no dynamic QoS negotiation.
- **A subscription's depth is what it keeps** (zenoh). The receive ring holds
  4 samples by default (a build knob), and a subscription asking for more is
  granted, and reports, the ring's depth: `ros2 topic info -v` reads
  `KEEP_LAST (4)` for a default-QoS nano-ros subscription where a stock one
  reads `KEEP_LAST (10)`. Every other policy reads as stock does, deadline,
  lifespan and liveliness included (phase-556 W6). A transient-local
  publisher likewise reports the depth it retains.
- **Static CONNECTION, dynamic GRAPH** (amended 2026-08-30, phase-381). This
  line read "**No dynamic discovery** — peers static via `nros.toml` / Kconfig
  locator", which conflated two things and was half wrong for two years.

  What is still true: **the locator is configured, not discovered.** A nano-ros
  node is told where its router / agent / peer is; it does not find one by
  broadcasting. That is a real divergence and it is not going away — it is what
  lets an image with no multicast and a fixed memory budget come up
  deterministically.

  What was never true, and is now demonstrably not: that the node cannot READ
  the graph. Both real backends already ran the machinery — the zenoh shim
  declares and queries `@ros2_lv` liveliness tokens, and `nros-rmw-cyclonedds`
  PUBLISHED `ros_discovery_info` so stock `ros2 node list` could see us — so a
  nano-ros node was visible in the ROS graph while unable to answer "is anyone
  subscribed to this topic". That asymmetry, not the absence of a feature, is
  what issue 0791 filed and phase-381 closed: twelve `rmw` graph slots, filled
  on zenoh and (for node names) on Cyclone, reachable from all three languages.

  **Cyclone answers the same eleven as of phase-444 W3** — the DDS builtin
  topics (`DCPSPublication` / `DCPSSubscription`) say which endpoints exist, on
  what topic, with what type and granted QoS, and `ros_discovery_info` says
  which NODE owns each, which is the edge DDS itself does not have.

  **The twelfth is filled too, as of phase-467 Row 8, and the paragraph that
  stood here was wrong about why it was not.** It read: "`node_get_graph_guard_
  condition` is filled by NO backend and is classified `inert`: it would have
  to fire from Cyclone's own receive thread, which is the context the
  status-event slots decline for the same reason." The premise is false — the
  wake path has fired from Cyclone's receive thread since issue 0889, through a
  participant-level `data_available` listener, and `on_data_available` was
  already being called for `ros_discovery_info` samples and discarding its
  first parameter. The status-event slots decline that context because they
  would need a buffer, a lock and a safe place to deliver INTO; a graph-change
  edge needs none of the three, because it carries no payload. So the two are
  not the same case, and citing one for the other is what kept this slot empty
  for five phases.

  What the slot answers is not a READ but a PUSH: a callback fired when the
  graph this session can see changes. zenoh reads the change return of
  `zpico_graph_set_apply`, which it had always computed and discarded; Cyclone
  discriminates `on_data_available`'s reader against its three graph readers.
  Each is one line. The expensive half was the plumbing the ABI slot never had
  — a `Session` trait method, a `CffiSession` consumer, an adapter row, and an
  executor-owned install/clear pair so the backend never holds a pointer to the
  caller's guard condition (issue 1385's hazard, designed out).

  The ENVELOPE is stated, not silent, and the ledger row carries it:
  `rcl_node_get_graph_guard_condition` RETURNS a borrowed node-owned handle for
  a wait set, and we have neither an allocator at that seam (RFC-0018/0019:
  caller storage, status in the return) nor a wait set (RFC-0002: one executor
  per RTOS task). `nros_node_get_graph_guard_condition` is therefore upstream's
  NAME over `nros_node_create_guard_condition`'s SHAPE — `adopt-bounded`, not
  `adopt`. A backend with no graph answers `UNSUPPORTED` before anything is
  allocated, rather than handing back a guard condition nothing will ever fire.

  Three properties a caller must know, because they are what makes this
  honest rather than a claim of parity:

  * **It reports what has been DISCOVERED, and never blocks.** The first call
    after startup legitimately returns a partial graph. Poll; do not call once
    and conclude.
  * **An empty answer is "nobody seen yet", never "nobody exists."** It is not
    proof of absence.
  * **`UNSUPPORTED` is distinct from empty.** A backend with no graph at all —
    XRCE — says it cannot tell you rather than reporting nothing there.

  The remaining static piece is the locator. Saying "no dynamic discovery" for
  the whole area described a system we stopped being.
- **The stock node interfaces are on by default, with a per-image off
  switch** (amended 2026-11-14, phase-556 W13, user ruling 2026-11-13). Every
  node serves the six parameter services and publishes `/rosout` and
  `/parameter_events`, as an rclcpp node does, unless its image states
  `node_interfaces = "none"` in `system.toml`. Three differences remain:
  `/rosout` is VOLATILE where rcl's is TRANSIENT_LOCAL; a node does not
  subscribe to `/parameter_events` (decided in phase-556 W11: a set of
  `use_sim_time` is acted on where the parameter service applies it); and in
  a multi-node image
  only the first node publishes `/parameter_events` (phase-556 W14). The
  opt-outs are exactly two: PX4 (the flight stack serves its own
  parameters) and the RTIC entry, which registers neither interface (issue
  2559). The Pico W was a third until issue 2772: its board now derives the
  queryable table from each image instead of capping it at one.
- **No parameter callbacks**; parameters are read/write only.
- **No lifecycle-node graph** — a simplified state model for embedded executors.

## This catalog is now checked, not only written

`scripts/api-parity.py` (phase-379) extracts both surfaces from their real
sources — clang JSON AST for the C and C++ headers, rustdoc JSON for the Rust
crates — correlates them by normalised name, and reports every item that does
not correspond. `just check api-parity` runs it; `docs/reference/api-surface/*.json`
holds the recorded ROS 2 side so it runs on a host with no ROS install.

The reason is this RFC's own history, and it is worse than the first telling.
It shipped calling the Rust error `RclrsError`, and added a note correcting
itself to `NanoRosError` — a type that was in the crate and in no API. Two
labels, two years, and the name a user actually meets (`NodeError`) appeared in
neither; issue 0783 is the third correction, and the first one a run could have
made. Issue 0338 is the same failure one level down:
`Executor::spin` meant the OPPOSITE of `rclcpp::Executor::spin` here, and a
person reading found it, once. A catalog of API divergences that only a reader
can check will drift, because the API moves and the prose does not.

Two things are compared, and two are deliberately not. The comparison is against
the **public** ROS 2 API only — not rclcpp's callback type erasure, rcl's
wait-set plumbing, or the generated accessors of `rcl_interfaces`, which are
codegen output on both sides and belong to RFC-0023/0033. And a divergence
applied SYSTEMATICALLY is stated once as a signature rule rather than repeated
per site: `rcl` threads an `rcl_allocator_t *` through six entry points and
nano-ros has one global allocator, so it appears in none of them — one sentence,
not six rows.

Everything the rules do not cover is expected to have a row in
`docs/reference/api-parity-ledger/` (one JSON file per row, grouped by topic; `SCHEMA.md` there) naming the platform constraint that
justifies it. The ledger's verdicts are deliberately narrow — `divergence`
requires naming a constraint (`no_std`, no exceptions, no allocator, no runtime
env, single-threaded transport), so "we preferred it this way" cannot be
recorded as one.

**The first run also corrected the reading of where we stand.** Against rclcpp
there are ZERO argument divergences among shared names; what differs is
coverage. Against rclc+rcl there are 32, of which 24 are five systematic
decisions (no allocator, compile-time options, no argv, callbacks bound at
creation, handles that carry their node) and 8 are open. Against rclrs the
`nros` facade exports 709 items rclrs has no equivalent for. Phase 379 W2–W5
classify and settle these; until then this RFC's catalog is accurate about the
divergences it lists and silent about a much larger set it never enumerated.

The five systematic rules belong in this RFC's tables once W4 has checked each
constraint still holds; they live in `scripts/api_parity/signature_rules.py`
meanwhile, where deleting one re-opens every row it covers.

## Alternatives considered

- **Keep divergences in per-RFC notes only.** Rejected — no single porting
  reference; stale mislabels (the `RclrsError` name, then `NanoRosError`) go
  uncaught, twice in the same row.
- **Aim for byte-for-byte ROS 2 API parity.** Rejected — impossible under
  `no_std`/no-exceptions; the divergences are the point of the project.

## Open questions

1. Should this RFC carry per-language migration snippets (rclcpp→nros side by
   side), or link to a `book/` migration chapter? Proposed: keep the catalog
   here; put runnable side-by-sides in `book/`.
2. Track convergence opportunities (e.g. a hosted-only `std`-backed mode closer
   to rclrs)? Proposed: out of scope; note if it arises.
3. ~~**Which rclrs do we mirror?**~~ **Settled 2026-08-25: the latest release,
   `v0.7.0`**, which is what this RFC already claimed. The correlator's recorded
   surface was 0.5.1 until then and is now derived from the `v0.7.0` tag
   (`docs/reference/api-surface/rclrs.json` carries the commit). The bump grew
   the reference surface from 129 records to 213 and produced two findings worth
   keeping:
   - **rclrs gained ACTIONS**, which 0.5.1 did not have, and modelled them as a
     TYPESTATE chain (`RequestedGoal` → `AcceptedGoal` → `ExecutingGoal` →
     `TerminatedGoal`). rclcpp_action uses `async_send_goal` with a shared
     `ClientGoalHandle`. **ROS 2 does not agree with itself here**, so "match
     ROS 2" has no single answer for actions and W5 has to pick a side and say
     which.
   - **rclrs converged on our timer model.** 0.7.0 has
     `create_timer_inert`/`_oneshot`/`_repeating` — the same three modes our
     `TimerMode` carries, arrived at independently. Several rows this campaign
     recorded as divergences against 0.5.1 are now shape agreements with
     different placement.

## Changelog

- 2026-11-25 -- the Pico W keeps the stock node interfaces: its board derives
  its queryable table per image instead of capping it at one (user ruling,
  issue 2772). The opt-outs are PX4 and the RTIC entry.
- 2026-11-21 -- "Domain ID" rewritten for the stated domain and its run-time
  override; "Environment variables" added, one row per RFC-0140 D12
  divergence (discovery range, `RMW_IMPLEMENTATION`, `ROS_DOMAIN_ID` on
  embedded, logging, security, precedence). phase-581 W16.

- 2026-11-14 -- the stock node interfaces (six parameter services, `/rosout`,
  `/parameter_events`) are on by default with a per-image off switch; the
  opt-outs are the Pico W, PX4 and the RTIC entry (issue 2559). phase-556 W13.

- 2026-08-25 — the Errors row named its type for the third time and, for the
  first time, one the checker can see: **`nros::NodeError` + `nros::TransportError`**.
  `NanoRosError` and `RclReturnCode` were not renamed, they were DELETED
  (issue 0783) — nothing produced them and the facade never exported them, so
  the row had documented a dead type since phase 84.D1 settled `NodeError`.
  Also recorded that our numeric ABI (`NROS_RET_*`) is its own space rather
  than `rcl_ret_t`'s, and that the Rust API has no numeric code at all.
- 2026-08 — the catalog gained a checker (`scripts/api-parity.py`, phase-379)
  and a ledger (`docs/reference/api-parity-ledger.json`). Recorded the first
  run's finding that the C++ lane has no argument divergences at all, the C lane
  has 32, and the Rust facade over-exports; opened the rclrs-version question.
- 2026-06 — created (Draft). Consolidated the type/error/domain-id/naming/
  execution/omitted-surface divergences from RFC-0018/0021/0022/0002 + code;
  noted the stale `RclrsError` → actual `NanoRosError` naming.
