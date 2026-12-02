---
id: 3029
title: "The island Zephyr configure's rerun edge names twelve submodule roots, four of them empty, so a pin bump nothing reads demands the island snapshot regen"
status: resolved
type: tech-debt
severity: low
area: [build, zephyr, ci]
found: 2026-11-29
resolved: 2026-12-03
resolved_in: "fix-3029-locate-watch-per-row"
related: [2957]
---

## What happens

On main 433ccb0c51, the RERUN_CMAKE edge of the island-shaped Zephyr image
(`examples/workspaces/island-shaped`, image `island_bringup:zephyr`) names
twelve submodule ROOT directories:

```
packages/rmw/xrce/xrce-sys/micro-cdr
packages/rmw/xrce/xrce-sys/micro-xrce-dds-client
packages/rmw/zenoh/zpico-sys/mbedtls
packages/rmw/zenoh/zpico-sys/zenoh-pico
third-party/dds/cyclonedds
third-party/freertos/kernel
third-party/freertos/lwip
third-party/px4/PX4-Autopilot
third-party/px4/px4-rs
third-party/threadx/kernel
third-party/threadx/netxduo
third-party/tracing/Tonbandgeraet
```

The edge names the directory, not files inside it. Four of the twelve were
uninitialised, empty directories in the worktree that measured this
(`mbedtls`, `PX4-Autopilot`, `px4-rs`, `Tonbandgeraet`), and they were on the
edge anyway. So the configure cannot be reading files inside them. Several
(PX4, ThreadX, FreeRTOS) belong to no part of a Zephyr image. Two other
submodules (`third-party/nuttx/nuttx`, `third-party/qemu/qemu`) are absent
from the edge, so it is a fixed set from the code, not "every submodule".

Issue 2957's drift check (PR #4841) lists the edge's tracked inputs in the
snapshot's `inputs.txt` and hashes a submodule root by its pin, because a pin
move under a root the configure really reads can change the snapshot. That
choice is the conservative one. The cost is that a pin bump of any of the
twelve (a PX4 or ThreadX bump, say) now needs `just check
island-shaped-zephyr-regen` or an `Island-Snapshot: checked` trailer, though
it cannot change what this configure reads.

## Where the roots come from (unverified)

These sites append directories, or rows a tool prints, to
`CMAKE_CONFIGURE_DEPENDS` on the Zephyr road. Which one names these twelve
has not been traced:

- `zephyr/cmake/nros_cargo_build.cmake`: the `input <path>` rows of
  `nros dev image west-leaf-sizing`;
- `zephyr/cmake/nros_image_kconfig.cmake`: two row-driven appends;
- `zephyr/cmake/nros_discovered_config.cmake`: the application config dirs
  (directories by design, for discovery; not these roots).

The configure stamp's own inputs (`nros locate configured`,
`NROS_LOCATE_INPUTS`) do not name them.

## Fix

Find the producer and narrow its rows to the FILES the configure reads under
each root (or drop a root the image never reads). Then a pin bump of an
unrelated submodule leaves the island edge, and `inputs.txt`, untouched.

Acceptance: after the fix, the island image's RERUN_CMAKE edge names no
submodule root that is empty in a fresh `just setup-worktree` worktree, and
`just check island-shaped-zephyr-regen` then `just check
island-shaped-zephyr` hold, with `inputs.txt` shrinking by the dropped roots.

## Resolution

The producer was `cmake/NanoRosLocate.cmake`, not any of the three
suspected sites above: `_nros_locate_register_inputs` registered the UNION of
every `[source.*]` row's watch inputs (`NROS_LOCATE_INPUTS`) on every
configure. The CLI now also prints each row's own list
(`NROS_LOCATE_WATCH_<ROW>`, plus `NROS_LOCATE_ENV_ROW_<VAR>`), and the module
registers a row's list only when `nros_locate_source` / `nros_locate_var`
actually asks for that row. `check-locate-configure-inputs` gained a case
that moves an unasked row's input and requires no re-configure; main's
module fails it.

Regenerated on 2026-12-03 (`Island-Snapshot: checked 20f6c2afd56f8e8f`):
`inputs.txt` went from 138 to 127 lines, all removals. Eleven of the twelve
roots left the edge. The one that stays, `packages/rmw/zenoh/zpico-sys/zenoh-pico`,
is populated and really read: the island image is a zenoh image, and
`zephyr/cmake/nros_rmw_zenoh.cmake` locates it.

