---
id: 3110
title: "Refusals reachable from an installed SDK told the user to run `git submodule update`, which only a checkout can do"
status: resolved
resolved: 2026-12-04
resolved_in: "each names `nros setup --source <name>` first and the submodule as the checkout alternative"
type: bug
severity: medium
area: [setup, sdk, ux, zephyr, cyclonedds]
related: [issue-3109]
found: 2026-12-04
---

## What happens

Reported by the NXP 175 session on an installed `nightly-2026-12-03` SDK: a
Zephyr Cyclone build with no Cyclone source stopped with

```text
Cyclone DDS source not found at <SDK>/share/nano-ros/third-party/dds/cyclonedds.
Run: git submodule update --init third-party/dds/cyclonedds
```

An installed SDK is not a git checkout, so the remedy cannot work there. The
command that does is `nros setup --source cyclonedds-src`, or `nros setup
--workspace <ws>` for every source a workspace needs.

## Sweep

`git grep -nE 'git submodule update' -- cmake zephyr 'packages/**/*.rs'
'packages/**/*.cmake' 'packages/**/CMakeLists.txt'`, plus messages that name
a submodule without that phrase. Each printed remedy was read for whether a
user of an installed SDK can reach it:

| Site | Before | Now |
| --- | --- | --- |
| `zephyr/cmake/nros_rmw_cyclonedds.cmake` | submodule only | `nros setup --source cyclonedds-src` / `--workspace`, then the checkout's submodule |
| `nros-board-freertos/build.rs` (kernel sources absent) | submodule only | `nros setup --source freertos-kernel`, then the submodule |
| `nros-board-threadx/build.rs` (port sources absent) | submodule only | `nros setup --source threadx`, then the submodule |
| `nros-cli-core` `drift.rs` (a source off its pin; fires for the `store` rung too) | `git submodule update` | `nros setup --source <name>`, then the submodule |
| `ProvideCycloneDDS.cmake` (no Cyclone to build) | "the project root defaults to its submodule" | names `nros setup --source cyclonedds-src` |

Already right, unchanged: cyclonedds-sys, the XRCE client and micro-CDR
build scripts, nros-zpico-build's zenoh-pico and mbedtls refusals, and the
metadata refresh. Each names `nros setup --source <name>` first and the
submodule as the alternative. `model_location.rs`'s missing launch resolver
gives the checkout steps and the installed path (`scripts/install.sh`) as
separate lines.

Left alone on purpose: `cmake/bootstrap.cmake` runs `git -C <repo>
submodule status` and exists only in a checkout; `sdk_store.rs`'s strings are
error context for the store's own git operations, not remedies; and
`stale_guard.rs` explains the in-tree CLI's own build stamp, which exists
only in a checkout.
