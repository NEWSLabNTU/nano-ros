---
id: 3112
title: "C++ `wait_for` inside a callback discards REENTRANT and busy-polls to its timeout, while its doc says it drives the executor"
status: resolved
type: bug
severity: high
area: [cpp, executor]
related: [phase-599, rfc-0108, rfc-0089, issue-2848]
found: 2026-12-04
resolved: 2026-12-05
resolved_in: "#5503: the in-callback reply waits poll and report; `spin_until_future_complete` refuses; RFC-0108 D9 amended; the book's recipe"
---
## What happens
A timer callback sends a request and waits for the reply, and the server is
in the same image on the same executor level:

```cpp
auto f = client->async_send_request(req).share();
f.wait_for(10ms);
```

The reply never comes.

- `call: blocking` in the contract: entry codegen refuses the image, because
  both endpoints run on level `default` and a blocking call there deadlocks.
- `call: async`: the image builds, and every wait times out. The server
  callback runs only after the client callback returns.

Reported on GitHub as #5493 by the downstream L4 project while it ported
Autoware C++ nodes (0.6.0-nros11, Humble, zenoh, boards `linux` and
`s32z270-freertos`). For that project it is the island phase-1 exit criterion.

## Cause
`FutureAndRequestId::wait_for` (`packages/api/nros-cpp/include/rclcpp/future.hpp`)
calls `(void)nros_cpp_spin_once(executor_, slice)` and discards the result.
Inside a dispatch, `spin_once` returns `NROS_CPP_RET_REENTRANT`
(`RawDispatchGuard::enter`, `packages/api/nros-cpp/src/lib.rs`), so the loop
polls `is_ready()` until the budget runs out and never runs another callback.
`Future::wait`, by contrast, propagates REENTRANT at once.

The same discard is in every C++ wait that loops on `spin_once` without
reading its result (swept with
`git grep -n "nros_cpp_spin_once(" -- packages/api/nros-cpp/include`):

- `rclcpp::Future::wait_for`, including its zero-budget check (`future.hpp`);
- `DrivenSharedFuture::wait_for` and its unbounded `get()`, behind
  `share()` (`detail/driven_future.hpp`), the path the report itself uses;
- `rclcpp::spin_until_future_complete` and the executor form
  `detail::spin_executor_until_future_complete` (`rclcpp.hpp`).

Unbounded, the last two and `get()` never return inside a callback. Upstream
rclcpp throws when `spin_until_future_complete` is called from a callback of
the executor that is spinning. `Future::wait` and `Stream` read the result
and propagate REENTRANT.

The doc comments in `future.hpp` and `polling_client.hpp` say `wait_for`
"drives the executor the client was created on while it waits". Inside a
callback that is false.

## What is by construction, and what is not
A server on the client's own level can never answer inside the client's
callback, because its callback needs the worker the client holds
(`packages/core/nros-orchestration-ir/src/blocking_calls.rs`). No change to
`wait_for` can make that work. The supported same-level shape is an async
send whose reply is taken on a later tick.

A server on a MORE URGENT level, or in another image, is different: it
preempts or runs elsewhere, and its reply reaches the client without this
executor spinning.

**Ruled by the user on 2026-12-04:** inside a callback, `wait_for` and
`DrivenSharedFuture::wait_for` / `get()` poll for the reply without driving
the executor, and say so when that cannot succeed (a bounded wait that runs
out; an unbounded `get()` as it starts). This is a documented exception to
RFC-0108 D9's refusal. `spin_until_future_complete` refuses there, returning
`INTERRUPTED`.

## Fix
See [phase-599](../../roadmap/archived/phase-599-rclcpp-porting-gaps-l4.md) W1: stop
discarding REENTRANT, correct the doc, and document and test the supported
shapes.

## Resolution (2026-12-05)

Done as ruled, in #5503 (47f4a8c208).

- `Future::wait_for`, `DrivenSharedFuture::wait_for` and `get()` stop driving
  the executor at the first refused spin and poll the future
  (`rclcpp::detail::wait_slice`). A bounded wait that runs out reports once
  that a same-level server cannot answer; an unbounded `get()` reports as it
  starts polling.
- Both `spin_until_future_complete` forms report and return `INTERRUPTED`
  inside a callback.
- The docs in `future.hpp`, `polling_client.hpp` and `driven_future.hpp` say
  what happens inside a callback. The book's "Waiting for a reply inside a
  callback" (`book/src/reference/rclcpp-compatibility.md`) gives the
  supported shapes. RFC-0108 D9 records the exception.
- Held by `client_wait_in_callback_runtime.cpp` under `just check cpp-runtime`.
