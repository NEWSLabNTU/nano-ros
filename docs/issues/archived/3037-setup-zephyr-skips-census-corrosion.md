---
id: 3037
title: "`nros setup` skips Corrosion on a Zephyr board, and a C/C++ image's metadata probe needs it"
status: resolved
type: bug
severity: high
area: [cli, setup, zephyr, cmake]
related: [1839, 2608]
found: 2026-11-29
resolved: 2026-11-29
resolved_in: "fix/setup-corrosion-by-road"
---

## What happened

The weekly book probes of 2026-11-29 were red on six tracks: `zephyr`,
`zephyr-cpp`, `zephyr-mps2-c`, `zephyr-mps2-cpp`, `renode-nucleo` and
`renode-nucleo-cpp`. Each one ran its chapter's `nros setup <zephyr board>`
and then `nros build`, which stopped in `sync: source metadata`: the C or
C++ node's host configure could not find the pinned Corrosion in the SDK
store. The release commit ef0adcd9d2 has the same defect. Adding
`nros setup --tool corrosion` after the board's setup made the probes pass
there.

Weekly run 46245821786 (main 8e832439a6), triaged by host 139. Each red
track failed at `cmake/NanoRosCorrosion.cmake`'s refusal ("the pinned
Corrosion is not in the SDK store, and a configure does not fetch it"), then
printed "No probe in this workspace succeeded, so this is refused even under
NROS_PROBE_FAILURE=warn." `nros setup zephyr` listed 3 packages and
`nros setup nucleo-f767zi-zephyr` 4. Neither listed Corrosion, yet both
ended "ready". `nros setup linux` in the same run listed it. The control
tracks in the same run passed: `zephyr-rust`, `zephyr-mps2`,
`renode-nucleo-rust`, and the `zephyr-west-app` variants, none of which
probes a C/C++ node. Two more faults showed up along the way:

- `check_host_toolchain`, which names a missing Corrosion before any
  configure, was called only by the entity census, not by the metadata probe.
- The refusal's own remedy promised that `nros setup <board>` provisions
  Corrosion "for every board with a CMake road". For a Zephyr board it did
  not.

## Cause

`nros setup <board>` provisioned Corrosion only when the board's device
build takes the CMake road (issue 1839's rule). A Zephyr board takes the
West road, so it got none. But before any image builds, `nros build` runs
the host metadata probe of every C/C++ node: a host CMake configure that
reaches `nros_resolve_corrosion()` whatever the board. Since phase-485 W8
(no configure-time fetch) a missing Corrosion failed that probe. Until
issue 2608 (2026-11-16) a failed probe was only a warning, and the image
built on default sizes. Since then it stops the build.

## Affected releases and workaround

Present in 0.6.0-nros12 (release commit ef0adcd9d2), which ships with it as a
known issue. Every Zephyr board is affected (native_sim, mps2-an385 and
nucleo-f767zi among them) whenever the project has a C or C++ node. Pure-Rust
images and the CMake-road boards are not.

Workaround: after `nros setup <zephyr board>`, run

```bash
nros setup --tool corrosion
```

A project whose build already failed needs nothing more: measured at
ef0adcd9d2, a C++ native_sim talker that failed for want of Corrosion
built and ran after `nros setup --tool corrosion`, with its `build/` left
in place. The book's Zephyr and Renode starters carry this step until the
fix ships.

## Fix

- `nros setup` provisions Corrosion for every board that has a road for a
  C/C++ graph (`driver_for(platform, true)` is CMake or West). That is derived
  from the builder, not from a per-board list. esp32, which has no such road,
  still gets none.
- Before any C/C++ probe configures, the metadata probe runs the host
  preflight (`check_host_toolchain`: compilers, cmake, ninja, the host Rust
  target, the store's Corrosion). If the host is missing something, each
  C/C++ component fails its probe with that line and its remedy, judged by
  the run's probe-failure policy. No failure marker is written for it, so the
  repair takes effect on the next build.
- The refusal in `NanoRosCorrosion.cmake` now promises Corrosion for every
  board that builds C or C++ nodes, which is what `nros setup` now does.

Measured on host 175: with a store that has every tool but Corrosion,
`nros build` of a fresh C++ project names the missing Corrosion and
`nros setup --tool corrosion`. With the real store, the same project builds.
