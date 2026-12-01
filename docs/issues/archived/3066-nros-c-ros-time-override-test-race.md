---
id: 3066
title: "nros-c's `ros_time_override_drives_a_ros_clock` races `ros_time_agrees_with_the_rust_surface` over the process-global ROS time override"
status: resolved
type: bug
severity: medium
area: [testing, time]
related: [issue-3064, issue-0789]
found: 2026-12-01
resolved: 2026-12-01
---

## Measured

Found during issue 3064's load acceptance, on host 241 (session nros 241
manager), 2026-12-01: 12 concurrent loops, each running the nros-c lib test
binary whole 150 times with `cargo test`, host load 72 to 229. One run failed
in `clock::tests::ros_time_override_drives_a_ros_clock`: `left` was the wall
time, `right` was `1234.5`.

## Why

`nros_core::Clock`'s ROS time override is process-global. That test's own
comment says so: "the override is process-global (as it is in Rust), so
separate `#[test]`s would race". It is therefore one test, but another test in
the same module, `ros_time_agrees_with_the_rust_surface`
(`packages/api/nros-c/src/clock.rs`), calls
`Clock::clear_ros_time_override()` with no lock. When it runs between the
first test's `rcl_set_ros_time_override` and its read, the ROS clock reads the
wall time.

This is issue 3064's class: a global test override serialised, if at all, only
among some of the tests that read it. Issue 3064's sweep named nros-node's
`sim-time` guard (`time_source::set_active`, plus
`Clock::clear_ros_time_override` in its `Drop`) as the remaining candidate,
and this is the same override.

## Fix direction

Every test that sets or reads the ROS time override takes the same guard, in
every crate that does (nros-core's clock tests, nros-c's clock tests and
nros-node's `SimTimeGuard`), or the override becomes something a test can
scope to its own thread, as issue 3064 did for the node identity. Acceptance:
the 12-loop campaign with 0 failures in either test, and the mutation that
removes the guard from `ros_time_agrees_with_the_rust_surface` reddens it.

## Resolution

Fixed by the shared RosTimeOverrideTestGuard (this PR); see the fix commit for the change, its tests, its mutation and its sweep. Acceptance is the campaign above at 0 failures, run on a gate host.
