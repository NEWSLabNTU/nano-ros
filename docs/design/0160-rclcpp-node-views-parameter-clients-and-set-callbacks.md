---
rfc: 0160
title: "Freestanding node-interface views, parameter clients and set-parameter callbacks"
status: Draft
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7745"]
amends: [0096, 0089]
supersedes: []
superseded-by: null
---

# RFC-0160 — Freestanding node-interface views, parameter clients and set-parameter callbacks

**Status:** Draft (2026-12-25). Work: #7745. Opened on a user ruling: reopen three rclcpp
surfaces the API parity ledger had declined, and design them for an RTOS. A
second ruling the same day fixed the frame: **freestanding C++ only, with no
hosted/non-hosted distinction; the same design on every platform, Linux
included.** That ruling restates RFC-0096's decision. This RFC applies it to
three surfaces that RFC-0096 never reached.

## Summary

Three upstream rclcpp surfaces are absent or hosted-only today:

1. the `get_node_topics_interface()` / `get_node_timers_interface()` /
   `get_node_services_interface()` slices, which generic helper libraries take
   instead of a node;
2. `rclcpp::AsyncParametersClient` and `rclcpp::SyncParametersClient`, the
   client half of the parameter services;
3. the set-parameter callbacks: `add_on_set_parameters_callback` (Humble), plus
   `add_pre_set_parameters_callback` and `add_post_set_parameters_callback`
   (Jazzy).

All three rest on one missing piece: a freestanding `rclcpp::Parameter`. Today
`Parameter::get_name()`, `as_string()` and every `as_*_array()` exist only under
`NROS_CPP_STD`. An on-set callback that cannot ask a parameter its name cannot
do anything useful, so that piece comes first, as D0.

Every decision below follows one rule. **The API names no `std` type. It works
in fixed storage. Where ported code spells a `std` type, deduction (not a gate)
lets that spelling bind wherever the toolchain has the type.** This is
RFC-0096 D8's move, carried from parameters into return values and callback
arguments.

## Usage evidence

Counted over the Humble branches of Nav2, ros2_controllers, geometry2 and
Autoware (survey of 2026-12-25):

| surface | use | where |
| --- | --- | --- |
| interface slices | 71 `get_node_topics_interface`, 59 `get_node_services_interface`, 6 `get_node_timers_interface` | Mostly `tf2_ros::CreateTimerROS` (base + timers handed to `rclcpp::create_timer(base, timers, clock, period, cb, group)`). A few `topics->resolve_topic_name(...)`. Two `services->add_client/add_service`. |
| `AsyncParametersClient` | 56 uses, one project | Nav2, and only in tests. Production code uses `SyncParametersClient` for a one-shot remote read at boot (Autoware's `wait_for_param`). |
| `add_on_set_parameters_callback` | ~85 sites, 1–8 per node | Almost all cache a new value into a member. 183 Autoware files spell `std::vector<rclcpp::Parameter>`. |
| pre/post-set callbacks | 29 uses | Jazzy only. Absent from Humble entirely. |

## D0 — `rclcpp::Parameter` is freestanding, and its accessors return views

`Parameter` and `ParameterValue` lose their `NROS_CPP_STD` blocks. The accessors
keep upstream's names and return fixed-storage views:

| accessor | returns | the view offers |
| --- | --- | --- |
| `get_name()` | `rclcpp::ParameterName` | `c_str()`, `size()`, `==`/`!=` against anything with `c_str()` or a `const char*` |
| `as_string()` | `rclcpp::ParameterString` | same as above |
| `as_bool_array()`, `as_integer_array()`, `as_double_array()`, `as_byte_array()` | `rclcpp::ParameterArray<T>` | `size()`, `empty()`, `operator[]`, `data()`, `begin()`/`end()` |
| `as_string_array()` | `rclcpp::ParameterArray<ParameterString>` | as above |

**Interop by deduction, not by gate.** Each view carries one constrained
conversion template:

```cpp
// names no std type; binds std::string where <string> exists
template <typename S, typename = decltype(S(static_cast<const char*>(nullptr), ::size_t{}))>
operator S() const { return S(c_str(), size()); }
// ParameterArray<T>: binds std::vector<T> (any range-constructible container)
template <typename C, typename = decltype(C(static_cast<const T*>(nullptr), static_cast<const T*>(nullptr)))>
operator C() const { return C(begin(), end()); }
```

So `std::string s = p.as_string();` and `std::vector<double> v =
p.as_double_array();` compile unchanged on any toolchain that has those types.
`auto& v = p.as_double_array();`, `p.get_name() == "gain"` and range-for compile
everywhere. The signature is the same on every target. Only the user's own
choice of type decides whether a `std` container gets built.

**Storage.** A `Parameter` owns its value in a fixed inline buffer. The store
already bounds every slot it holds, so the buffer is sized to the store's
largest slot, which the build knows. A `Parameter` handed to a callback is the
same type. It borrows nothing, so keeping one past the call is safe.

This absorbs step 1 of GitHub #7743 (retiring the hosted parameter pieces) for
`Parameter`, `ParameterValue`, `NodeParametersInterface` and the on-set
callback. #7743 keeps everything else.

## D1 — The topics, timers, services and parameters slices are `NodeInterfaceHandle`s

The existing non-owning `node_interfaces::NodeInterfaceHandle<Tag>` (base,
clock, graph, logging, waitables) gains four tags:

| slice | members provided | disposition |
| --- | --- | --- |
| `NodeTopicsInterface` | `resolve_topic_name(name, only_expand = false)`, which returns `rclcpp::ResolvedName` (a fixed view, as in D0, sized to the image's topic-name bound); `get_node_base_interface()` | ADOPT-BOUNDED |
| `NodeTimersInterface` | used only through `rclcpp::create_timer` (below) | ADOPT-BOUNDED |
| `NodeServicesInterface` | the name exists; `add_client` / `add_service` are dependent `static_assert`s. Entities are created through the node, never handed in. | REFUSE-LOUD |
| `NodeParametersInterface` | `has_parameter`, `declare_parameter`, `get_parameter`, `get_parameter_overrides`, with deduced name parameters (RFC-0096 D8). It becomes freestanding; the hosted class goes. | ADOPT-BOUNDED |

`LifecycleNode` returns the same handles.

**`rclcpp::create_timer(base, timers, clock, period, callback, group = nullptr)`**
is a free function over the two handles. It creates the timer on the node the
handles name, through the same arena path `Node::create_timer` takes. The
callback is stored inline (`NROS_CPP_CALLBACK_CAPACITY`, RFC-0096 open question
1), and the timer counts against the image's declared timer pool. This is what
makes `tf2_ros::CreateTimerROS` compile unchanged.

`node_interfaces::NodeInterfaces<...>` (19 uses, Iron+) is out of scope and
keeps its ABSENT row.

## D2 — Parameter clients over the generated `rcl_interfaces` services

`AsyncParametersClient(node, remote_node_name = "")` and
`SyncParametersClient(...)` are ordinary service clients. They speak
`rcl_interfaces/srv/{GetParameters, SetParameters, SetParametersAtomically,
ListParameters, DescribeParameters, GetParameterTypes}` to the remote node's
parameter server. They are built from the same `create_client<Srv>` machinery
any user client uses, so they cost what five clients cost and count against the
image's declared client pool.

* **Bounds.** The `rcl_interfaces` request and reply types are generated with
  bounds that nano-ros ships in its own `nros-codegen.toml` defaults: the
  number of parameters per request, the name length, and the string and array
  value lengths. `NROS_PARAM_CLIENT_MAX_PARAMETERS` (default 16) bounds one
  request.
* **Async.** `get_parameters(names, callback = {})` returns a
  `rclcpp::DrivenSharedFuture<ParameterList>`. `ParameterList` is a
  fixed-capacity sequence of D0 `Parameter`s, with the same conversion template
  to `std::vector<Parameter>`. `names` is deduced: an initializer list of
  literals, an array, or any range of things with `c_str()`. The callback is an
  inline callable.
* **Sync.** `SyncParametersClient::get_parameters(names, timeout)` drives the
  node's executor until the reply arrives or the timeout expires. Called from
  inside a callback it cannot drive the executor. It returns an empty list and
  logs the refusal, never blocking. `wait_for_service(timeout)` and
  `has_parameter` follow the same rule.
* `set_parameters`, `set_parameters_atomically`, `list_parameters` and
  `describe_parameters` follow the same two shapes.

The `REFUSE-LOUD` `SyncParametersClient` added for GitHub #6969 is replaced, not
extended.

## D3 — Set-parameter callbacks are inline callables over a parameter span

**On-set (Humble).**
`add_on_set_parameters_callback(F callback)` returns
`OnSetParametersCallbackHandle::SharedPtr`:

* **The callback** is stored inline in a registry slot. It is invoked with
  `const rclcpp::ParameterSpan&` (a pointer + count over D0 `Parameter`s). It
  returns anything with a `successful` member, optionally with a `reason` that
  has `c_str()` or is a character array. Upstream's
  `rcl_interfaces::msg::SetParametersResult` qualifies.
* **Ported callbacks bind unchanged, and dispatch stays heap-free.** If `F`
  is not invocable with `ParameterSpan` but its argument type is
  range-constructible from it (a lambda written
  `const std::vector<rclcpp::Parameter>&`), the slot keeps ONE container of
  that type, built and reserved **at registration** to the store's largest
  batch (the atomic-set bound, a build-time number). Each call clears and
  refills it within that capacity. D0 `Parameter`s hold their values inline,
  so the refill never allocates. A callback written `const auto&` takes the
  span directly and keeps no container. See "Real-time and memory guarantee"
  below.
* **One write per call, as upstream.** Upstream's `set_parameters` runs the
  callback once per parameter; only `set_parameters_atomically` hands it a
  batch. Ours does the same. The store gains a batch path for the atomic
  service and the atomic setter, so the callback sees the whole batch exactly
  when upstream's does.
* **The `reason` reaches the wire.** The store's hook answers a `bool` today
  and drops `reason`. It changes to answer `(successful, reason)`, with the
  reason copied into a fixed buffer (`NROS_PARAM_REASON_CAPACITY`, default
  128 bytes; longer text is truncated and says so) and returned in the
  `~/set_parameters` reply.
* **The handle** is a reference-counted handle to its registry slot, in the
  same block-pool form RFC-0096 D5 item 4 gave publishers (GitHub #7083): heap
  on the native host, a static pool slot elsewhere. When the last copy is
  destroyed, the callback unregisters. `remove_on_set_parameters_callback(h)`
  unregisters early.
* **Registry size** becomes a knob, `NROS_PARAM_MAX_SET_CALLBACKS` (default 8,
  up from the hard-coded 4; the survey's busiest node registers 8). A full
  registry returns a null handle and logs. It never evicts somebody else's
  hook.

The existing function-pointer + token form stays, as the C-shaped spelling.

**Real-time and memory guarantee** (user ruling, 2026-12-25: keep the `std`
convenience, but keep the RT and memory-bound guarantees):

* **Registration may allocate, dispatch never does.** Every allocation the
  nano-ros path makes for a callback happens when it is registered, which is
  setup time, as upstream's. Invoking a callback (validation, the span or
  reserved container, the vote, the reason copy) touches only storage that
  already exists.
* **The bound is static and stated:** slots × (inline callable + reason buffer),
  plus, for a callback over a `std` container, that container's reservation
  (batch bound × `sizeof(Parameter)`). The store caps a batch at the same bound,
  so the reservation can never be outgrown.
* **The same on every platform.** No build switch changes it.
* **Outside the guarantee:** allocations the user's own callback body makes,
  for example `std::string s = p.as_string();`. That is their code's cost,
  exactly as in any other callback. The documentation recommends `const auto&`
  and the views for code that must stay allocation-free.

**Pre-set and post-set (Jazzy, edition-gated).** These live in the same
registry, with the same handle and the same inline storage:

* **Pre-set** gets `rclcpp::ParameterEditList&`: the proposed writes, editable,
  with room for `NROS_PARAM_PRESET_EXTRA` (default 4) parameters added by the
  callback. Upstream's `std::vector<Parameter>&` binds through the same
  reserved-at-registration container, copied back after the call; it is
  reserved to the batch bound plus the extra room. An addition past capacity fails the whole set
  with a reason.
* **Post-set** gets `const ParameterSpan&` after the store commits, and returns
  nothing.

## D4 — What stays an edit (RFC-0096 D5 additions)

1. A helper function that takes `const std::vector<rclcpp::Parameter>&` and is
   called *with the span* (e.g. Autoware's `update_param(parameters, name,
   value)` called inside a span-taking callback). Write the callback over
   `const std::vector<...>&` (D3's reserved container), or make the helper a
   template.
2. `services->add_client(...)` / `add_service(...)` (D1, REFUSE-LOUD).
3. A `SyncParametersClient` call inside a callback returns empty instead of
   blocking (D2). Upstream deadlocks a single-threaded executor there, so
   nothing that worked upstream stops working.

## Ledger rows this changes

| key | from | to |
| --- | --- | --- |
| `cpp:Node::get_node_topics_interface`, `_timers_`, and the lifecycle twins | absent / declined | adopt-bounded |
| `cpp:Node::get_node_services_interface`, and the lifecycle twin | absent / declined | refuse-loud |
| `cpp:AsyncParametersClient` | absent / declined | adopt-bounded |
| `cpp:SyncParametersClient` (+ members) | refuse-loud | adopt-bounded |
| `cpp:Node::add_on_set_parameters_callback` (+ lifecycle) | adopt-bounded, hosted | adopt-bounded, freestanding, reason carried |
| `cpp:Node::add_pre_set_parameters_callback` / `_post_` (+ remove) | absent / declined | adopt-bounded (jazzy) |

## Work items (sub-issues of the tracking issue)

* **W0 — D0.** Freestanding `Parameter` / `ParameterValue` views and conversion
  templates. Measure the inline buffer on mps2-an385 and native.
* **W1 — D3 on-set.** Inline registry, span dispatch, the reserved-at-registration container, the
  store's batch path and reason, the handle pool, the knob.
* **W2 — D3 pre/post-set** (jazzy).
* **W3 — D1.** The four slices and free `create_timer`. Acceptance: upstream
  `tf2_ros::CreateTimerROS` compiles unchanged in a port fixture.
* **W4 — D2.** Bounded `rcl_interfaces` codegen defaults and both clients.
  Acceptance: a fixture reads and sets another node's parameters, native and
  one RTOS.
* **W5.** Ledger rows, RFC-0096 D5 additions, and a port fixture with an
  Autoware on-set callback written over `std::vector`, compiled unchanged, plus
  a test that counts allocations across dispatch and asserts zero after
  registration.

Each work item's acceptance includes **the same source compiling on FreeRTOS
and native**. That is the ruling made testable.

## Open questions

1. ~~**Is deduced interop in D0/D3 within the ruling?**~~ **Answered
   2026-12-25 (user): keep the convenience, keep the RT and memory bounds.**
   Deduced interop stays. The `std` container a ported callback names is
   reserved at registration, so dispatch never allocates (see "Real-time and
   memory guarantee" in D3). #7743 follows the same rule: an interop site may
   allocate only at setup, never on a dispatch path.
2. **The inline `Parameter` buffer size** (W0 measures it). If the store's
   largest slot makes every `Parameter` large, the fallback is a view that
   borrows the store with a generation check. Keeping a `Parameter` past a
   write would then fail loudly rather than read stale data.
3. **The registry default (8)** comes from the survey's busiest node. A
   derived count (the image's declared components × a per-node figure) would be
   tighter. The knob comes first; derivation can follow.
