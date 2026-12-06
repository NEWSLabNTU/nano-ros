---
guideline: 118
title: A router started by hand runs with its own zenoh library
category: F
status: active
source:
- rfc-0075
gate:
- router-sourced-twins
nets: []
incidents:
- 774
since: 2026-12
---

# GL-0118 — A router started by hand runs with its own zenoh library

## Rule

A `rmw_zenohd` started by hand runs from a shell that sourced ROS's
`setup.bash` (or `activate.sh`), so the loader pairs it with the `libzenohc.so`
it was built against.

## Why

It links by SONAME: without the vendor directory on `LD_LIBRARY_PATH`,
another `libzenohc.so` on the default path wins, and the router SEGVs mid-startup
instead of failing to load (issue 0774: 13 of 20 lanes red with only `signal:
11`).

## How to apply

Two zenoh-c installs side by side is a supported state; pairing is the
caller's job. The fixtures pair it themselves (`paired_zenoh_library_dir`). To
ask who owns a `/lib/...` file, query the resolved path (`/lib` is a symlink on
merged-`/usr`).
