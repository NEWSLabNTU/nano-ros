---
id: 3025
title: "Component instance caps are hand-set (default 2), never derived from how many nodes of a class the image runs"
status: resolved
type: tech-debt
severity: low
area: [sizing, components, c-api, codegen]
related: [issue-1033, issue-1130, rfc-0100]
found: 2026-11-28
resolved: 2026-11-28
resolved_in: "the change that adds this line"
---

## What

Two pools bound how many nodes of ONE component class an image may run:

- Rust: `NROS_RUNTIME_MAX_CLASS_INSTANCES`. This sizes each
  `nros::node!` class's `ComponentSlotStorage` (`nros-macros`) and is read
  by `packages/api/nros/build.rs` from env, then a platform/board rung, then
  a builtin 2.
- C: `RCLC_C_COMPONENT_MAX_INSTANCES`. This sizes `RCLC_C_COMPONENT`'s
  per-package instance table (`rclc/component.h`). It is a header default of
  2, raised by a `-D` on the component's compile. It arrives with the fix for
  the C components that used to share one instance.

Neither is derived. The model knows exactly how many launch nodes name each
package (`pkg`/`exec`), but an image running three nodes of one class still
needs a hand-set knob or `-D`. Without one, it gets a boot-time refusal: a
loud one, naming the package and the knob. That is correct but avoidable.
Every other pool here is a DEFAULT derived from the image's declarations
(issue 1033's rule), with the builtin kept only for an image that states
nothing.

## Shape of the fix

- **Count.** The entity inventory counts nodes per `(pkg, class)` from the
  resolved model, the same set the generated entry instantiates. That gives
  the largest count for any Rust class and a per-package count for C.
  Without a model, nothing is stated and the builtin 2 stands.
- **Rust.** Add a derived rung for `RUNTIME_MAX_CLASS_INSTANCES` (the max
  over classes), carried the way the other runtime knobs are on each road:
  the cargo leaf's generated config, cmake's `NROS_DERIVED_*` and the west
  resolver. A stated knob still wins.
- **C.** The cap is a per-PACKAGE compile definition beside
  `NROS_PKG_NAME`, which is set at three sites today
  (`cmake/NanoRosNodeRegister.cmake` ×2, `cmake/NanoRosVerbs.cmake`). It
  has to reach every road a C component builds on: cmake, west, and the
  NuttX board's recompile of `SOURCES`. That makes it a carrier question
  (canonical-build-path.md), not a formula: one source of the count, and a
  check that each road carries it.
- **Test.** A three-instance C image and a three-instance Rust image boot
  with no `-D` and no knob. A stated value below the count still refuses at
  boot, naming the package.

## Why it is not in the correctness fix

The correctness fix (one instance per node, refusal past the cap) is
self-contained and boots every in-tree image, none of which runs more than
two nodes of one class. Derivation touches the inventory, the knob
registry's rung for one knob, and per-package delivery on four build roads.

## Fix

- **Count.** The entity inventory counts launch nodes per package
  (`class_instances_of`, carried through `ImageFrame` as the monitor rows
  are). The sizing descriptor states the largest as `[image]
  class_instances`. It is refused, never guessed, for an inventory that saw
  no model, and on the standalone-leaf declaration road.
- **One rule.** `nros_sizing_descriptor::class_instances::resolve(stated,
  counted, knob)` gives the stated value, else the count, else the builtin
  2. A stated value below the count is an `Err` naming the knob, what was
  stated, and what the launch tree needs.
- **Rust.** `packages/api/nros/build.rs` sizes `MAX_CLASS_INSTANCES` with
  that rule. A stated `NROS_RUNTIME_MAX_CLASS_INSTANCES` (env, Kconfig or the
  board rung) still wins, and one below the count is a build error.
- **C.** The count rides in the per-build `nros_config_generated.h` as
  `RCLC_DERIVED_C_COMPONENT_INSTANCES`, written by nros-c and by nros-cpp's
  agreeing copy from the same reader. `<rclc/component.h>` defaults the cap
  to it and refuses a `-D` below it at compile time.
  - **Why the header, not a per-package define beside `NROS_PKG_NAME`:** the
    cmake inventory fragment is produced mid-configure, after the component
    targets exist. Every C component already compiles against the per-build
    header on every road (issue 1569 put NuttX on it).
  - **Trade-off:** it is the image-wide largest count, not a per-package one,
    so a package running fewer nodes gets spare slots. That matches the Rust
    store, which also sizes every class from one number.

Acceptance, on host 139 (2026-11-28):

| Road | Image | Count carried |
|---|---|---|
| cmake | `workspace-features-c-qos-talker` (linux, one talker) | descriptor and header 1 |
| west | `zephyr_mps2_c_lifecycle_pair_xrce` | 2; 3 with a third talker |
| NuttX | `nuttx-c-zenoh-talker` (qemu-armv7a) | descriptor 1, the header nuttx_ffi_build compiles against 1 |
| cargo | `workspace-features-rust-lifecycle` with three talkers | descriptor 3, `MAX_CLASS_INSTANCES = 3` |

- **Three instances, no `-D`, no knob.** The C image printed `Published: 0`
  three times with no refusal. The Rust image ran until the 8 s timeout with
  no registration error.
- **Refused below the count.** The Rust image built with
  `NROS_RUNTIME_MAX_CLASS_INSTANCES=2` stops with "stated as 2, but this
  image's launch tree starts 3 nodes of one component package".
  `check c-link-smoke` preprocesses the C header both ways: a count of 3
  gives a cap of 3, no count gives 2, a stated 2 against 3 fails to compile,
  and a stated 4 is accepted. Against the header before this change, the
  count is ignored (the cap reads 2) and a stated 2 compiles.
- **Self-tests.**
  `the_class_instance_count_is_the_most_nodes_one_package_runs`
  (inventory) and `class_instances::tests` (the rule).

The three-instance launch files were temporary. Both were reverted, and the
fixtures rebuilt at their committed shape.

Seen on the way, not in scope: the three-node Rust run logged that three
`/parameter_events` messages were not published because the change log
filled between flushes. That is a separate sizing question for parameter
events at three parameter nodes.
