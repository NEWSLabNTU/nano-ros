---
id: 2726
title: "Whether an image crate bundles a backend is decided twice: in Rust (`image_crate_bundles`) and again in `cmake/NanoRosImageCrate.cmake`"
status: resolved
type: tech-debt
area: [cmake, rmw, build]
severity: low
found: 2026-11-19
resolved: 2026-12-03
related: [2705, rfc-0071, rfc-0094]
---

## What is duplicated

Issue 2705 made the NuttX make road refuse every RMW the generated image crate
does not bundle. The Rust side states the rule as
`RmwDescriptor::image_crate_bundles()` (`packages/cli/cargo-nano-ros/src/rmw_descriptor.rs`):
`[rmw.link]` strategy `umbrella` plus a Rust register crate. The CLI's refusal
(`nros locate nuttx-cargo-config`) asks it.

`nros_image_backend()` in `cmake/NanoRosImageCrate.cmake` makes the same
decision on its own, from the dispatch rows `NROS_RMW_LINK_STRATEGY` and
`NROS_RMW_REGISTER_CRATE`:

```cmake
if(NOT NROS_RMW_LINK_STRATEGY STREQUAL "umbrella" OR NOT NROS_RMW_REGISTER_CRATE)
```

Two spellings of one rule. If one changes without the other, the refusal and
the image disagree: the road either refuses a backend the crate would bundle,
or lets through one it leaves out, which is issue 2705's silent image with no
backend.

## Held for now

`check-image-crate-bundling-agreement` (`just check image-crate-bundling-agreement`)
runs `nros_image_backend()` in cmake script mode for every RMW the scan
announces and compares it with the CLI's answer
(`nros dev rmw dispatch --known --image-bundles`), in both directions. Its
negative controls mutate the dispatch rows and require the gate to go red.

## Direction (option ii)

`nros dev rmw dispatch --lines` emits a Rust-computed row (for example
`NROS_RMW_IMAGE_BUNDLED ON|OFF`), and `nros_image_backend()` reads that row
instead of deciding. The gate then has nothing to compare and is deleted.

The CLI and `NanoRosRmwDispatch.cmake` must move together: the module
FATAL_ERRORs on a row it does not know, and on a row it expects that the CLI
does not emit. So a cmake tree that expects the new row REFUSES an older CLI
that lacks it. That is a loud refusal, not a silent drop of the backend, and
the CLI freshness stamp already refuses a stale in-tree CLI on most roads
before the dispatch query runs. Check the roads that run a released/prebuilt
CLI against a newer tree (the SDK store, a consumer's pinned CLI) and say in
the fix what they print.

## Resolved

Option (ii). `nros dev rmw dispatch` emits `NROS_RMW_IMAGE_BUNDLED ON|OFF`, from
`RmwDescriptor::image_crate_bundles()`, the decision the NuttX make road's refusal
already asks. `nros_image_backend()` reads the row instead of deciding again. With
one decision there is nothing to compare, so `check-image-crate-bundling-agreement`,
its cmake harness and `--known --image-bundles` are deleted.

An older CLI against this tree: `nros_rmw_dispatch()` already FATAL_ERRORs on a row
it expects and the CLI does not emit. The message now says the `nros` it ran is
older than the cmake tree and names the rebuild. That is loud, never a silent image
with no backend. Which roads can meet it:

- A checkout whose in-tree CLI was built before this change. The direction above
  assumed the freshness stamp refuses it first; it does not: `dev` is not one of
  the verbs `stale_guard::command_is_guarded` lists, so the dispatch query runs,
  omits the row, and this FATAL_ERROR fires. Its remedy, `just setup-cli`, is
  the right one.
- A CLI from outside the tree (the SDK store, `PATH`, a configure cached with
  `-D_NANO_ROS_CODEGEN_TOOL`) against this tree: the same FATAL_ERROR, naming
  that binary's path, so the reader sees which `nros` is old.

Measured with a stub `nros` that drops the row (a `cmake -P` harness calling
`nros_rmw_dispatch(zenoh)`): configure stops with the message above, naming the
stub. The real CLI gives `NROS_RMW_IMAGE_BUNDLED` ON for zenoh and xrce, OFF for
cyclonedds and uorb, the same answers the deleted cmake rule gave.

