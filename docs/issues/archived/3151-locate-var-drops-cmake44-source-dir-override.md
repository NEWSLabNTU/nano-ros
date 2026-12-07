---
id: 3151
title: "Under CMake 4.4, `nros_locate_var` drops a user's `-D<X>_SOURCE_DIR`, because CMake documents it as project()'s variable"
status: resolved
type: bug
severity: medium
area: [build, cmake]
related: [2533, 1280]
found: 2026-12-07
resolved: 2026-12-07
---
## Seen

On a host with CMake 4.4.4, `just check fast` fails in
`check-locate-configure-inputs`, a gate that landed on main the day before
with issue 2533:

    check-locate-configure-inputs self-test: FAILED — a -D over the interop pin: []

The self-test configures with `-DCYCLONEDDS_SOURCE_DIR=<another tree>` and
expects the interop-override line. No line was printed. The merge queue's
runners use an older CMake, so the gate is green there. The pre-push hook
runs the same gate, so on a CMake 4.4 host it refuses every push.

## Cause

`nros_locate_var` keeps a CACHE entry only when the user made it, and it
recognised that by CMake's help string for a `-D` entry, "No help, variable
specified on the command line." CMake 4.4 does not use that string for every
`-D` entry. A name of the shape `<X>_SOURCE_DIR` or `<X>_BINARY_DIR` gets the
documentation of project()'s variable instead, typed or not. Measured:

    -DCYCLONEDDS_SOURCE_DIR=/x       -> "Top-level source directory for the named project. ..."
    -DCYCLONEDDS_SOURCE_DIR:PATH=/x  -> the same
    -DFREERTOS_DIR=/y                -> "No help, variable specified on the command line."
    -DFOO_BINARY_DIR=/z              -> "Top-level binary directory for the named project. ..."

So under 4.4, `nros_locate_var(CYCLONEDDS_SOURCE_DIR)` unset the user's own
`-D`, and the build used the ladder's answer instead. The override was lost
silently, and that is exactly what the interop announcement exists to
prevent.

## Fix

Both of CMake's help strings for a `-D` entry count as the user's choice. A
board module's `set(... CACHE ...)` writes its own documentation string, so
issue 1280's rule (drop those) is unchanged. This is the one site that reads
the help string (`git grep -n 'specified on the command line' -- cmake
scripts packages`).

The gate's interop self-test is the regression check. It configures with
`-DCYCLONEDDS_SOURCE_DIR`, so it fails on any CMake that documents the name
the way 4.4 does.
