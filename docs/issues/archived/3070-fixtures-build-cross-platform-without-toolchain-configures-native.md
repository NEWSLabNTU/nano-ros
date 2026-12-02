---
id: 3070
title: "fixtures-build.sh run bare for a cross platform configures its cmake rows as a native host build, and the error names Cyclone instead of the missing toolchain"
status: resolved
type: bug
severity: low
area: [build, fixtures]
related: [1846]
found: 2026-12-01
resolved: 2026-12-03
---

**Found by** nros 142 while moving the threadx-riscv64 Rust examples. It cost
one false defect report: a "broken" Cyclone leaf road, filed as a release
concern and then retracted.

## What happens

`scripts/build/fixtures-build.sh` builds a platform's `builder = "cmake"` rows
with `nros_cmake_configure_if_needed "$dir" "$dir/$sub" $defs
$NROS_CMAKE_EXTRA_DEFS`. For a cross platform, the toolchain file and the SDK
cache variables arrive only through `NROS_CMAKE_EXTRA_DEFS`, which each
platform's `just <platform> build-fixtures` recipe exports before calling the
script. Examples are `just/freertos.just`, `just/nuttx.just` and
`just/threadx-riscv64.just`; the last one passes
`-DCMAKE_TOOLCHAIN_FILE=cmake/toolchain/riscv64-threadx.cmake` plus
`THREADX_DIR`, `NETX_DIR`, the codegen tool and the Cyclone msg-to-IDL path.

Run bare, the script accepts the cross platform, exports an empty
`NROS_CMAKE_EXTRA_DEFS`, and configures every cmake row as a **native** build.
Measured on an aarch64 host with ROS 2 Humble installed:

```
scripts/build/fixtures-build.sh threadx-riscv64 rust cyclonedds
```

All five `examples/rv-virt-threadx/rust/*` Cyclone rows failed at configure.
None of them recorded a `CMAKE_TOOLCHAIN_FILE` in its `CMakeCache.txt`; the
configure printed `Rust Target: aarch64-unknown-linux-gnu`, found the host's
ROS Cyclone, and stopped with:

```
-- nano-ros: CycloneDDS via find_package (/opt/ros/humble/lib/aarch64-linux-gnu/cmake/CycloneDDS)
CMake Error at packages/rmw/cyclonedds/nros-rmw-cyclonedds/cmake/NrosRmwCycloneddsTypeSupport.cmake:49 (message):
  NrosRmwCycloneddsTypeSupport.cmake requires CycloneDDS::ddsc (include it
  after find_package(CycloneDDS)) or a pre-set IDLC_EXECUTABLE for
  direct-compile (embedded) builds.
```

Nothing in that output names the missing toolchain or the recipe that
supplies it. The same leaf, configured with the recipe's flags on a main
checkout, succeeds: CycloneDDS is self-provisioned from source and idlc comes
in through `IDLC_EXECUTABLE`. The tier-2 and nightly ThreadxRiscv64 lanes go
through the recipe and are green.

## Why

Issue 1846 already handled this gap for `linux`, the one platform the script
can derive defaults for (`nros_native_cmake_extra_defs`). A cross platform has
no such fallback, and nothing refuses the call. Native is what CMake does with
no toolchain file, so the failure shows up wherever the native build first
disagrees with the target. On this host that was Cyclone.

## Fix direction

Make the script refuse to build cmake rows for any platform other than
`linux` when `NROS_CMAKE_EXTRA_DEFS` carries no `-DCMAKE_TOOLCHAIN_FILE=`. The
refusal should name `just <platform> build-fixtures` as the entry point, and
should say what it found rather than starting a configure that cannot be
right. Cargo rows are unaffected: they carry their target in the generated
settings.

## Resolved (2026-12-03)

`fixtures-build.sh` refuses cmake rows on any platform other than `linux` when
`NROS_CMAKE_EXTRA_DEFS` is **unset**, before any census or configure, and
names the recipe that supplies the toolchain (`just freertos build-fixtures`),
derived from the justfile that calls the script for that platform.

The rule keys on *unset*, not on "no `-DCMAKE_TOOLCHAIN_FILE=`" as the fix
direction suggested, because one non-linux platform is a host board:
`freertos-posix` configures natively, with no toolchain file. Its recipe now
states the defs empty (`NROS_CMAKE_EXTRA_DEFS=`), so set-but-empty means "a
recipe decided", and unset means "called bare". That needs no list of which
platforms cross-compile.

As of this fix only three platforms have cmake rows: `linux` (derives its own
defs, issue 1846), `freertos` (its recipe passes the toolchain) and
`freertos-posix` (host). The threadx-riscv64 rows this issue measured have
since moved off the cmake builder.

Regression case: `check-fixture-id-guard.sh` runs the bare `freertos cpp`
call and requires rc 2 naming the recipe.
