---
guideline: 65
title: Find, start and name the zenoh router through the helpers
category: F
status: active
source:
- rfc-0075
gate:
- zenohd-flag-invocations
- zenohd-router-overrides
nets: []
incidents:
- 609
- 653
- 654
since: 2026-12
---

# GL-0065 — Find, start and name the zenoh router through the helpers

## Rule

nano-ros ships no zenoh router; the router is ROS's `rmw_zenohd`. Resolve
it with `nros_zenohd_bin`, start it with `nros_router_exec` or `just zenohd`,
and tell a user with `nros_router_hint`. Never spell its install path. A
router that is not started through `nros_router_exec` takes the shared router
config (`nros_router_overrides`, `router_overrides()` in Rust).

## Why

It links the same `libzenohc.so` as the `rmw_zenoh_cpp` a ROS node uses,
so it cannot drift from it, which a vendored router did (issue 0609). A spelled
install path breaks on every other host (issues 0653/0654).

## How to apply

Resolution order is `NROS_RMW_ZENOHD`, then `AMENT_PREFIX_PATH`, then
`$ROS_DISTRO` under `/opt/ros`; PATH and an `/opt/ros/*` glob are deliberately
not searched. `third-party/zenoh/zenoh/` and `build/zenohd/` no longer exist; a
doc naming either is stale.
