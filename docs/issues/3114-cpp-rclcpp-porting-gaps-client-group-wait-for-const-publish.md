---
id: 3114
title: "rclcpp porting gaps: `create_client` with a callback group, `wait_for` without std::future, and a deep-const publisher handle"
status: open
type: limitation
severity: medium
area: [cpp]
related: [phase-599, rfc-0089]
found: 2026-12-04
---
## What happens
Three source-compatibility gaps in `packages/api/nros-cpp/include/rclcpp/`,
each hit while porting Autoware C++ nodes. Reported on GitHub as #5496 by
the downstream L4 project (0.6.0-nros11, Humble, zenoh, boards `linux` and
`s32z270-freertos`).

1. **`create_client` with a callback group.** There is no
   `create_client<S>(name, qos, group)` overload (`node.hpp`). The
   future-style overload returns `Owned<PollClient<S>>`, which does not bind
   to `rclcpp::Client<S>::SharedPtr` (`ClientHandle<S>`, `client.hpp`).
2. **No `wait_for` on the move-only future without std::future.** On
   `s32z270-freertos`, `FutureAndRequestId::share()` is a `static_assert`
   refusal, which is clear. But `wait_for` needs `NROS_CPP_HAS_STD_FUTURE`
   (`polling_client.hpp`), so the only wait that works on every target is
   `future.wait(executor_handle, timeout_ms, resp)`, which needs the executor
   handle.
3. **Deep const on the publisher handle.** `owned.hpp` makes
   `operator->() const` return `const T*`, and `Publisher::publish` is
   non-const (`publisher.hpp`). So `void f() const { pub_->publish(m); }`,
   the usual Autoware shape, fails with "discards qualifiers". Upstream's
   `shared_ptr` is shallow-const.

## Want
1. The group overload, and a handle that converts to `Client<S>::SharedPtr`
   (or a documented replacement).
2. A chrono `wait_for` on the move-only future that works on every target.
3. Shallow const for the handle types, or a const `publish`.

Work: [phase-599](../roadmap/phase-599-rclcpp-porting-gaps-l4.md) W3.
