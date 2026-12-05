# Phase 599 — rclcpp porting gaps found by an Autoware port

**Status (2026-12-05). DONE: W1, W2, W3a and W3c are on main; W3b needed no
API change, and its build check (#5516) is in the merge queue. Issues 3112,
3113 and 3114 are resolved.** Owner: nros 139.

The downstream L4 project ported Autoware C++ nodes onto nano-ros (boards
`linux` and `s32z270-freertos`, zenoh, Humble) and filed three gaps on
GitHub (#5493, #5495, #5496). Each is a place where stock rclcpp source does
not compile, or compiles and does the wrong thing. RFC-0089's rule applies:
an adopted name either conforms or refuses at compile time with a message
naming the replacement. W1 is the island phase-1 exit criterion for that
project, so it goes first.

The other half of the same report, five CLI, codegen and build-tree findings
(GitHub #5494 and #5497 to #5500), is phase-600
(`phase-600-l4-autoware-cpp-port-findings.md`, owner nros 118). Between them
the two phases hold all eight reports.

Every message an item adds that a user can see names the API, the node or
the command, and carries no issue, phase or RFC id (user ruling 2026-11-12).

## Work items

### W1 — `wait_for` inside a callback says what it cannot do

- **Status:** DONE (2026-12-05, #5503, 47f4a8c208)

[Issue 3112](../../issues/archived/3112-cpp-wait-for-swallows-reentrant.md).
`FutureAndRequestId::wait_for` discards `spin_once`'s REENTRANT inside a
callback, so it busy-polls to its timeout. Its doc says it drives the
executor, which is false there.

- Stop discarding REENTRANT at every site that loops on `spin_once` without
  reading it: `Future::wait_for`, `DrivenSharedFuture::wait_for` and `get()`,
  and both `spin_until_future_complete` forms (issue 3112 lists them).
  Correct the doc in `future.hpp`, `polling_client.hpp` and
  `driven_future.hpp`.
- `spin_until_future_complete` inside a callback reports the refusal and
  returns `INTERRUPTED` whatever the ruling, because upstream throws there.
- Document the supported shapes with a worked recipe:
  - **Same level:** an async send, with the reply taken on a later tick
    (`is_ready()` / `try_take`). This is the only shape that can work, by
    construction (`blocking_calls.rs`).
  - **More urgent level** (`[tasks.*]` / node overrides, `call: blocking`):
    the server preempts the client.
- **Ruled (user, 2026-12-04): poll.** Inside a callback, `wait_for` and
  `DrivenSharedFuture::wait_for` / `get()` stop driving the executor at the
  first refused spin and poll the future (`detail::wait_slice`). A bounded wait
  that runs out says once that a same-level server cannot answer; an
  unbounded `get()` says so when it starts polling. This is a deliberate,
  documented exception to RFC-0108 D9's refusal (amended the same day).
  Issue 2848's ruling for `wait_for_service` is unchanged.
- The user-facing recipe is the book's "Waiting for a reply inside a
  callback" (`book/src/reference/rclcpp-compatibility.md`).
- Acceptance: `client_wait_in_callback_runtime.cpp` on the stub backend
  (`just check cpp-runtime`). An unbounded `spin_until_future_complete` in a
  callback returns `INTERRUPTED`. The next-tick recipe receives its reply. A
  same-level `wait_for` times out after its budget and reports once. A reply
  staged from another thread while `wait_for` waits is `ready`, with no
  report. An unbounded `get()` reports once and returns that reply.

### W2 — The image entry constructs a stock NodeOptions component

- **Status:** DONE (2026-12-05, #5505, adc2075adf)

[Issue 3113](../../issues/archived/3113-cpp-image-entry-nodeoptions-component.md).
The generated C++ entry constructs only `X(rclcpp::NodeHandle)`. A stock
`X(const rclcpp::NodeOptions&)` component registered with
`RCLCPP_COMPONENTS_REGISTER_NODE` must build and run on the image road,
hosted and freestanding.

- Acceptance: a fixture component with only the NodeOptions constructor,
  built as an image on a host board and on a freestanding board, starts
  and is visible in the graph.
- **Notes (2026-12-05): how it landed (#5505).** The entry and
  `NROS_COMPONENT` build a component through `rclcpp::detail::construct_component`,
  which takes either constructor shape (detected with `decltype` probes, since
  Zephyr's minimal C++ library has no `std::is_constructible`).
  `RCLCPP_COMPONENTS_REGISTER_NODE` accepts a NodeHandle-only class too.
  `derived-sched-tasks-cpp`'s `stop_mode_operator` is now written in the stock
  shape: its native image runs with all four nodes ticking, and the queue's
  gate built its Zephyr sibling (freestanding). `component_nodeoptions_runtime.cpp`
  runs under `just check cpp-runtime` and is syntax-checked freestanding.

### W3 — `create_client` with a group, `wait_for` without std::future, a const `publish`

- **Status:** DONE (2026-12-05, #5506 and #5516)
- W3a and W3c landed in #5506 (57a610cebc). W3b needed no change, since
  main's ported surface already has it on arm-none-eabi; #5516, in the merge
  queue, adds the build check that holds it and the book note.

[Issue 3114](../../issues/archived/3114-cpp-rclcpp-porting-gaps-client-group-wait-for-const-publish.md).

- W3a: a `create_client<S>(name, qos, group)` overload, and a handle that
  converts to `rclcpp::Client<S>::SharedPtr`.
- W3b: a chrono `wait_for` on the move-only future on every target, with no
  `std::future`. It follows W1's ruling inside a callback.
- W3c: `void f() const { pub_->publish(m); }` compiles: shallow const on the
  handle types, or a const `publish`.
- Acceptance: compile tests for each shape on a hosted and a freestanding
  build, plus a runtime test for W3b.
- **Notes (2026-12-05).**
  - W3a and W3c (#5506): `create_client<S>(name, qos, group)` accepts the
    group `create_callback_group(type)` returns and refuses only a named group
    it cannot honour; the publisher's send verbs are `const`. Held by
    `client_group_overload_runtime.cpp` (`just check cpp-runtime`) and
    `const_publish_handle.cpp` (`just check cpp-headers`).
  - W3b, measured rather than built (#5516): `wait_for` needs only
    `std::future_status` and `<chrono>`, and arm-none-eabi's thread-less
    libstdc++ has both; only `std::promise` is missing, which `share()` alone
    needs. A package on an RTOS toolchain gets that surface by
    `find_package(rclcpp)` (or `ROS2_MAIN`), so upstream's
    `f.wait_for(10ms) == std::future_status::ready` already compiles there. The
    freestanding surface has no `<chrono>`, so no chrono `wait_for` can be
    written there; its wait stays `future.wait(executor, timeout_ms, out)`.
    The runtime half of the acceptance is W1's `client_wait_in_callback_runtime.cpp`,
    which drives the same `wait_for`.
