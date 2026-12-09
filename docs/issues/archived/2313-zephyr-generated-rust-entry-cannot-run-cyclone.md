---
id: 2313
title: "A generated Rust entry cannot run Cyclone DDS on threadx-riscv64 (\"no RMW backend is registered\"); the Zephyr half is fixed and measured"
status: migrated
type: bug
area: [cli, zephyr, rmw-cyclonedds]
severity: medium
found: 2026-11-07
related: [phase-535, 0155, 0163, 1288, phase-548, phase-531]
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5736
---

**Remaining (2026-12-05):** the threadx-riscv64 half; the Zephyr half re-measured 5/5 on main (a877dac37d).

**Home: [phase-535](../../roadmap/phase-535-example-reorg-and-cadence-ci.md)**, whose W5
and W6 keep the Cyclone leaves for it. Rehomed 2026-11-15 from
[phase-548](../../roadmap/archived/phase-548-three-languages-every-board.md) (archived).
**Parked, awaiting user ruling.**

## What happens

Phase-535 W4 gave the Rust workspace's behaviour bringups
`zephyr_<role>_cyclonedds` images. They are the first GENERATED Rust Zephyr
entries on Cyclone: every in-tree Rust Zephyr Cyclone image before them was a
hand-written leaf (`examples/zephyr/rust/<role>`, `zephyr_component_main!`).
Three defects stack, each hidden by the one before it:

1. **The entry does not build.** `nros build` writes the entry's `Cargo.toml`
   with no `[features]` row when the image's RMW has no rlib
   (`rlib_dep = ""` in `nros-rmw-cyclonedds/nros-rmw.toml`). The selection
   facade's `__nros_register_backends!(gated)` still emits
   `#[cfg(feature = "rmw-cyclonedds")]`, so the image's `-D warnings` clippy
   pass refuses it with `unexpected cfg condition value: rmw-cyclonedds`.
   Declaring the feature off (a `[features] rmw-cyclonedds = []` row from
   `builder::west_app` / `builder::entry`) clears it.
2. **No backend is registered.** With the feature declared and off, nothing
   registers Cyclone: `nros::main!`'s Zephyr arm calls only the facade's
   gated Rust `register()`, and Cyclone has none on this road. The leaf road
   works because `zephyr_component_main!` also calls the module's C hook
   `nros_app_register_backends()` (issue 0155). Calling that hook from the
   Zephyr arm of `nros::main!` too makes the boot reach `session open`.
3. **Publisher creation fails.** The boot then stops at
   `node declaration failed — NodeError::Transport(PublisherCreationFailed)`.
   The generated entry enables `nros/needs-type-descriptors` (the leaf did
   not), and the Zephyr arm never calls `__nros_register_type!`, whose
   Cyclone arm names `::nros_rmw_cyclonedds::register::<T>()`, a crate the
   Zephyr road does not link. Not investigated further.

Fixes 1 and 2 were measured on the native_sim images and then backed out of
the W4 PR, because without fix 3 nothing exercises them.

## Progress (2026-11-09, issue 2354)

- Item 1 is fixed on `main`: the generated entry declares `rmw-cyclonedds`
  off by default (`builder::west_app`).
- Item 2 is fixed by issue 2354: `nros::main!`'s Zephyr arm calls
  `nros_app_register_backends()`, and the module's Rust hook references
  Cyclone strongly.
- Item 3 did NOT reproduce on a talker: a generated `--lang rust --rmw
  cyclonedds` talker on native_sim publishes. The listener, service and
  action roles were not run, so item 3 is open for them.

  Measured later the same day on the same fix: all six roles boot past
  declaration, and the three pairs pass on native_sim (talker->listener
  `I heard: [Hello World: 2]`; service `Result of add_two_ints: 5`; action
  `Result received: [0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55]`). Item 3 does not
  reproduce.

Left (assigned to nros 133; phase-535 W6 skips these leaves): the six
`zephyr_<role>_cyclonedds` images (after issue 2365's PR B, #3345, since
their `prj-cyclonedds.conf` sets stack sizes), and retiring the listener,
service-server, service-client and action-client leaves. The action-server
leaf STAYS for its zenoh row (RFC-0122: `zephyr_rust_zenoh_action_goal_completion_rate`
reads its `reply-slot: refusals=` heartbeat, which the workspace action
server does not print); only its Cyclone row retires. Follow-up: give the
workspace action server that heartbeat, then retire the leaf.

## What W4 did instead

The Rust Cyclone pairs stay leaves: `examples/zephyr/rust/{listener,
service-server,service-client,action-server,action-client}` keep their
`cyclonedds` rows, and `packages/testing/nros-tests/tests/zephyr.rs`'s `resolve_example` reaches them
through `zephyr-dds-rs-<case>`. Their zenoh and XRCE rows moved to the
workspace images like every other language's. No coverage moved.

## Fix

Make a generated Rust Zephyr entry register Cyclone and its message types
(items 1 to 3), add the six `zephyr_<role>_cyclonedds` images to
`examples/workspaces/rust/src/{pubsub,service,action}_bringup`, and retire the
five leaves (phase-535 W6).

## Also on threadx-riscv64 (phase-535 W5)

Not Zephyr-only. The threadx-riscv64 Rust behaviour bringups got
`riscv_threadx_<role>_cyclonedds` images, and they BUILD on the cargo road,
but the listener boots to:

```
[ERROR] nros: cannot select an RMW backend — no RMW backend is registered
Executor::open failed: Transport(InvalidConfig)
```

The leaves link Cyclone through the Corrosion/cmake seam
(`build_threadx_cmake_rmw`), which registers the backend; the generated cargo
entry does not. So the five threadx-riscv64 Rust listener, service and action
leaves keep their Cyclone rows, as the Zephyr ones do, and their retirement
waits on this issue.

## Zephyr: done (2026-11-09)

The six images exist and the Rust Cyclone pairs run on them:
`zephyr_{talker,listener,service_server,service_client,action_server,action_client}_cyclonedds`
in `examples/workspaces/rust/src/{pubsub,service,action}_bringup`, Cyclone
domains 22/25/28 (`alloc::domain_of`, Rust's port index 0), each with its
leaf's own `prj-cyclonedds.conf`. These are the leaf's file and not the C
bringup's: the Rust service leaf's pthread counts (256) differ from the C
service bringup's (2048/1024). Six `[[workspace_fixture]]` rows,
`workspace-rust-zephyr-<role>-cyclonedds`. `packages/testing/nros-tests/tests/zephyr.rs`'s
`resolve_example` lost its Rust-Cyclone leaf special case.

Measured: `cargo nextest run -p nros-tests --test zephyr -E
'test(/cyclonedds_rust/)'` passes 5/5 on the images (talker and listener boot
smokes; pubsub, service and action e2e).

Retired (RFC-0122, no lost coverage; each cyclonedds row is an image row now):
`examples/zephyr/rust/{listener,service-server,service-client,action-client}`,
with their `Cargo.toml` excludes, `zephyr/module.yml` sample, nightly
`build-one` matrix entries, `nros_tests::zephyr` aliases and bringup-baseline
rows. `examples/zephyr/rust/action-server` STAYS a leaf for its zenoh row
(`zephyr_rust_zenoh_action_goal_completion_rate` reads its `reply-slot:
refusals=` heartbeat); only its cyclonedds row moved. Recorded in phase-535 W6.

Left open here:
- Follow-up: give the workspace action server that heartbeat, then retire the
  action-server leaf.
- The threadx-riscv64 half above (`riscv_threadx_<role>_cyclonedds` boots to
  "no RMW backend is registered") is not addressed.

## Re-measured on main (2026-11-10, nros 139)

On main with #3358 (`0224a4628d`) and #3424 (`55cf76d5af`), the
six `build-ws-rust-*-cyclonedds` native_sim images were rebuilt fresh with
`NROS_ZEPHYR_FIXTURE_FILTER='build-ws-rust-.*-cyclonedds' just zephyr build-fixtures`:

- #3358: the facade's `(gated)` arm calls the C hook for a backend with no
  rlib.
- #3424: the Zephyr arm selects the rmw the image declares.

`cargo nextest run -p nros-tests --test zephyr -E 'test(/cyclonedds_rust/)'`
passed 5/5:

- case_17 and case_18: boot smokes;
- case_10: pubsub;
- case_13: service;
- case_16: action e2e.

Items 1 to 3 are closed for Zephyr, including the undeclared-feature part
(item 1, which is how the images build at all).

**Why this stays open.** The 5/5 is Zephyr native_sim only. It did not
exercise:

- **threadx-riscv64.** `riscv_threadx_<role>_cyclonedds` booted to "no RMW
  backend is registered" on the cargo road, and that road links no Cyclone at
  all. #3358's C-hook call needs a hook that something defines, so it is not
  evidence for this road. Its leaves keep their Cyclone rows until it is
  measured.
- **The Zephyr action-server leaf.** It stays until the workspace action
  server prints the `reply-slot: refusals=` heartbeat.

## threadx-riscv64: status (2026-11-10)

Not fixed. Measured on `main` at `8c6a41d7fe`, on a scratch copy of
`examples/workspaces/rust` with `riscv_threadx_{talker,listener}_cyclonedds`
added (the tracked bringups have no such images):

- **The boot symptom above no longer happens; the configure refuses.** Since
  phase-545 W2 (`287321ceab`, four hours after the W5 measurement in
  `fe1cb8ebc4`), a generated cargo entry whose RMW has no rlib and whose board
  crate does not link it stops at `nros build` with RFC-0071 D7's refusal:
  `backend cyclonedds provides only a cmake target; a Rust-rooted build needs
  a sys_crate bridge ... board crate nros-board-threadx-qemu-riscv64 does not
  link it through rmw-cyclonedds`. So no image without a registration hook can
  be built any more; `builder::entry`'s test on that message is the
  regression check.
- **Same refusal on every cargo-road RTOS board but one.** `threadx-linux`,
  `mps2-an385-freertos`, `qemu-armv7a-nuttx` and `mps2-an385-baremetal` refuse
  the same way. `freertos-posix` builds: its board crate has `rmw-cyclonedds =
  ["dep:nros-rmw-cyclonedds-sys"]`, whose `vendored` build compiles Cyclone for
  the HOST. So does `linux`.
- **Nothing links Cyclone into a Rust image on these boards from cargo.**
  `nros-rmw-cyclonedds-sys`'s `vendored` build and `cyclonedds-sys` build for
  the host only. The ThreadX/NetX cross build of Cyclone exists only on the
  cmake road (`nros_provide_cyclonedds()` with the flags in
  `cmake/platform/nano-ros-threadx.cmake`), which is what the leaves use.

Fixing it needs one of two roads, and both are new capability, not a missing
call:

1. **Cargo road** (RFC-0071 D7's cargo-consumer x cmake-provider cell): give
   the board crate `rmw-cyclonedds` and let a `-sys` crate drive the cmake
   road's own Cyclone build for the target (toolchain file, ThreadX/NetX dirs,
   `nros_rmw_cyclonedds` + `ddsc` archives whole-archived, the riscv
   `libstdc++` the toolchain file already resolves). Keeps the per-image
   network and the Rust entry's `__nros_register_type!` path.
2. **CMake road** (RFC-0065 D3: cmake wins when the graph crosses languages):
   count a cmake-only backend the board does not link as non-Rust in
   `image_has_non_rust`. Measured by making the scratch node packages
   `nros_cmake` with a `nano_ros_node_register(LANGUAGE RUST)` CMakeLists (a
   leaf edit, so only a probe): the image then needs a C++ entry (the `c` pack
   refuses a `rust` component); with one it builds, boots, registers Cyclone
   (`nros_rmw_cyclonedds_register` from the board init and from
   `nros_cpp_init_rmw`), creates the participant and installs the listener
   component, then creates no `/chatter` topic or reader and prints nothing
   (gdb breakpoints; no `Subscriber created`). Left: synthesising the
   registration for a cargo-only node package, the entry language, the Rust
   node's Cyclone type descriptors on that road, and Rust logging under a C++
   entry. (Issue 2336, one network address per image in a shared configure,
   was fixed by #3472.)

Either is a design decision for phase-535 W6 / phase-548, not a fix inside
this issue, so the threadx-riscv64 Rust Cyclone leaves keep their rows.

**Deferred (maintainer, 2026-11-12).** The choice between the two roads is
deferred, so `examples/rv-virt-threadx/rust/talker` stays a leaf for both
RMWs (phase-531 W6).

**The threadx-riscv64 examples no longer wait on it (phase-531 W7,
2026-12-01).** The six `examples/rv-virt-threadx/rust/*` examples became
one-package workspaces without a generated Rust entry: each package keeps its
own `CMakeLists.txt` (the board's Corrosion import), and its images name it as
an owned `entry`, which the workspace's CMake road builds. Cyclone links on
that road, and `test_threadx_riscv64_cyclonedds_two_qemu_rust_pubsub` passes.
The question this issue asks, a GENERATED Rust entry that runs Cyclone, is
still open.
