---
id: 3064
title: "The environment-identity test hook writes process-global slots, so a node built by a parallel test in the same binary takes another test's name"
status: resolved
resolved: 2026-12-01
resolved_in: "#5171 (ddf820c25a): set_for_tests sets a view only the calling thread reads, in nros-node and nros-c; #5214 made it test-only"
type: bug
severity: medium
area: [testing, executor]
related: [2739]
found: 2026-12-01
---

**Found by** nros 142, as the one red in a full `just ci gate` run
(780 tests, 779 passed) on an unrelated branch.

## What happens

`build::check::node-std-tests` failed once under load:

```
executor::node::builder_tests::create_node_handle_prefers_a_flash_launch_rule_over_argv --- FAILED
panicked at packages/core/nros-node/src/executor/node.rs:4511:9:
assertion `left == right` failed
  left: "/from_argv"
 right: "/from_flash"
```

The host's load average was 12 to 21 during that gate. The test passes alone,
and it passed 300 of 300 back-to-back runs of the whole `nros-node --lib`
binary on an idle host. Twelve copies of that loop run concurrently (load
average about 96) reproduced it six times. They also failed a second test the
same way:

```
executor::tests::a_name_resolves_against_the_node_its_entity_registers_on
panicked at packages/core/nros-node/src/executor/tests.rs:20754:5:
  left: "/w0node/cmd"
```

`w0node` is not a name either failing test uses. It is the value the
environment-identity route tests install.

## Why

Issue 2739's fix (5bae583fde) keeps `$NROS_NODE_NAME`, `$NROS_NODE_NAMESPACE`
and the stated node count in process-global slots
(`executor/env_identity.rs`: `ENV_NODE_NAME`, `ENV_NODE_NAMESPACE`,
`COUNT_OVERRIDE`). That is correct for an image, because the environment is
process-wide.

The test hook `set_for_tests` writes those same slots. `route_tests` serialises
its own tests with a `Mutex`, but every other test in the binary that builds a
node (`NodeRecord` creation calls `env_identity::apply`; `types.rs` and
`spin.rs` read `resolve`, `renames_node` and `replaces_namespace`) reads the
slots without that lock. So while `one_stated_node_takes_the_env_name` holds
`w0node` with a stated count of 1, a node named `talker` in a parallel test
becomes `w0node`.

In the flash-rule test, that renamed node no longer matches the launch row,
which names `talker`. The argv rule names no node and still matches, so the
topic comes out `/from_argv`.

The same shape exists in a second binary: `nros-c`'s
`node.rs::env_identity_route_tests` calls the same hook under its own `LOCK`,
and no other `nros-c` test takes it.

## Reproduce

```
cargo test -p nros-node --lib --features alloc,log,sim-time,param-services,lifecycle-services --no-run
# then run the printed test binary with --test-threads=80 in a loop, under heavy CPU load
```

## Fix direction (as filed)

Either of these fixes both binaries. Fixing only `nros-node` leaves `nros-c`
with the same race.

- Run the route tests in their own process: `#[ignore]` them and run them with
  `--ignored` in a separate cargo invocation. `node-std-tests` already does this
  for the executor-backing latch tests, which have the same "process-global
  state" reason.
- Or make the hook's override visible only to the thread that installed it: a
  test-only owner check in `Slot::get` and `stated_count`. This must be reachable
  from `nros-c`'s tests too, where `cfg(test)` on `nros-node` is off, so it
  needs a `doc(hidden)` test seam rather than `cfg(test)`.

A flake here can fail a release lane, which costs a re-cut.

## Resolution

Fixed by #5171 (ddf820c25a), the second direction above. `set_for_tests`
no longer writes the process-global slots or a count override (both are
gone from the test path). It sets a view that only the thread that set it
reads: the caller passes a `ThreadKey` (the address of one of its own
thread-locals), and `view()` returns the view only where that key
matches. Every other thread reads the real slots, which no test writes.
`apply`, `renames_node` and `replaces_namespace` all read the one
`view()`. Both binaries are covered: `nros-node`'s
`executor/env_identity.rs` route tests and `nros-c`'s
`node.rs::env_identity_route_tests` pass the key. #5214 (issue 3076) then
compiled the view only into test builds (`cfg(any(test, feature =
"test-hooks"))`), so a shipped image's `view()` is the slot reads alone.

Tests, one per crate: a writer thread holds the route view and checks that
its own node IS renamed, so the view is live the whole time, while the test
thread builds (or, in `nros-c`, initialises) `talker` 2000+ times and
asserts it is never renamed or re-namespaced. Negative control: dropping
the `key() != owner` check restores the global behaviour, and both tests
fail.

Load run on host 241, 12 concurrent loops x 150 whole lib-test runs per
binary, load average 72 to 229: `nros-node` 0 failures in 1800; `nros-c`
17 in 1800, none in `env_identity` (16 `RefCell already borrowed` aborts in
the single-thread `nros-rmw` mutex, and 1 in
`ros_time_override_drives_a_ros_clock`), filed as issues 3065, 3066 and
3068.
