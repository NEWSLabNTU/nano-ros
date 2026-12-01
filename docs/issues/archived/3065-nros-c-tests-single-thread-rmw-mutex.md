---
id: 3065
title: "nros-c's lib tests run on parallel threads over `nros-rmw`'s single-thread `RefCell` Mutex, and abort with `already borrowed` under load"
status: resolved
type: bug
severity: medium
area: [testing, rmw]
related: [issue-3064]
found: 2026-12-01
resolved: 2026-12-01
---

## Measured

Found during issue 3064's load acceptance, on host 241 (session nros 241
manager), 2026-12-01: 12 concurrent loops, each running the nros-c lib test
binary whole 150 times with `cargo test` (tests as threads in one process),
host load 72 to 229. 17 of the 1,800 runs failed, none in `env_identity`:

- **16 aborted** with `RefCell already borrowed`, raised at
  `packages/core/nros-rmw/src/sync.rs:135`.
- 1 is issue 3066.

The same campaign over the nros-node lib test binary: 0 of 1,800.

## Why

`nros_rmw::sync::Mutex` has three implementations. With neither
`sync-spin` nor `sync-critical-section` enabled it is `nosync_impl::Mutex`, a
`RefCell` whose own comment says it is "only safe for single-threaded use",
with `Send` and `Sync` asserted by hand. The nros-c lib test build enables
neither feature, so it gets the `RefCell`. The test harness runs `#[test]`s on
parallel threads, so two tests that reach the same `nros_rmw` global at once
borrow it twice, and the second panics inside a `borrow_mut`, which aborts the
whole binary instead of failing one test.

nextest runs each test in its own process, so a nextest lane cannot see this;
`cargo test` (and anything else that runs one binary's tests as threads) can.

## Fix direction

A test build of nros-c is a hosted, multi-threaded process, so it should not
get the single-thread fallback. Either the nros-c test build (its
`test-harness` dev-dependency feature) turns on `nros-rmw/sync-spin`, or the
fallback refuses to compile when the harness is multi-threaded. Then sweep
every crate whose test binary reaches `nros_rmw::sync::Mutex` without a sync
feature. Acceptance: the same 12-loop campaign with 0 aborts, plus a
mutation that drops the feature and brings the abort back.

## Resolution

Fixed by sync-spin dev-dependency features (this PR); see the fix commit for the change, its tests, its mutation and its sweep. Acceptance is the campaign above at 0 failures, run on a gate host.
