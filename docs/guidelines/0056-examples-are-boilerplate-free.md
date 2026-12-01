---
guideline: 56
title: Copy-out examples are boilerplate-free
category: J
legacy:
- J1
status: active
source:
- rfc-0026
- rfc-0098
gate:
- example-cargo-dirs
- workspace-root-build-files
- example-workspace-members
nets:
- git grep -nE '#\[(unsafe\()?no_mangle|extern "C"|__nros_|-Wl,' -- examples ':!*/generated/*'
incidents: []
since: 2026-12
---

# GL-0056 — Copy-out examples are boilerplate-free

## Rule

`examples/**` contain only what a user should copy: no platform
scaffolding, macro plumbing, FFI shims, register glue or build workarounds
that belong in the board or platform crates, the codegen or the CMake
modules. An example's build configuration is generated.

## Why

If an example needs boilerplate, the framework has a gap; blessing the
boilerplate hides it (RFC-0026, RFC-0098 D1).

## How to apply

Read each example's `src/` and `CMakeLists.txt` for anything a ROS 2 user
would not recognize from the rclcpp/rclpy equivalent; file the gap. A
tracked `examples/**/.cargo/*` is gated.

Where a leaf `[env]` row goes now: a hardware budget to the board's `[knobs]`;
a link choice to `[image.<id>] transport`; an image-only knob to
`[image.<id>.knobs.<group>]`; a derivable pool nowhere. No workspace-root
`Cargo.toml`/`CMakeLists.txt` sits under `examples/{workspaces,templates}`.
