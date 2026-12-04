# Phase 599 — rclcpp porting gaps found by an Autoware port

**Status (2026-12-04). OPEN: W1 is in review (ruled by the user the same
day); W2 and W3 are open.** Owner: nros 139.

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

- **Status:** OPEN (in review, draft PR)

[Issue 3112](../issues/3112-cpp-wait-for-swallows-reentrant.md).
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

- **Status:** OPEN

[Issue 3113](../issues/3113-cpp-image-entry-nodeoptions-component.md).
The generated C++ entry constructs only `X(rclcpp::NodeHandle)`. A stock
`X(const rclcpp::NodeOptions&)` component registered with
`RCLCPP_COMPONENTS_REGISTER_NODE` must build and run on the image road,
hosted and freestanding.

- Acceptance: a fixture component with only the NodeOptions constructor,
  built as an image on a host board and on a freestanding board, starts
  and is visible in the graph.

### W3 — `create_client` with a group, `wait_for` without std::future, a const `publish`

- **Status:** OPEN

[Issue 3114](../issues/3114-cpp-rclcpp-porting-gaps-client-group-wait-for-const-publish.md).

- W3a: a `create_client<S>(name, qos, group)` overload, and a handle that
  converts to `rclcpp::Client<S>::SharedPtr`.
- W3b: a chrono `wait_for` on the move-only future on every target, with no
  `std::future`. It follows W1's ruling inside a callback.
- W3c: `void f() const { pub_->publish(m); }` compiles: shallow const on the
  handle types, or a const `publish`.
- Acceptance: compile tests for each shape on a hosted and a freestanding
  build, plus a runtime test for W3b.
