---
id: 3052
title: "`[board.flash]` cannot name a flash runner, so a board whose Zephyr default runner is not the attached probe cannot be flashed by `nros flash` or `nros test`"
status: resolved
type: bug
severity: medium
area: [cli, boards, flash]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/flash-monitor-batch"
---

## What happens

`[board.flash] method = "west"` defers the runner to Zephyr's
`runners.yaml`, and `nros flash` / `nros test` pass no `--runner`. For
mr_canhubk3 the board's default is `jlink`, while the bench has an MCU-LINK
driven by pyocd. Measured by NXP 175, main 79cc597954:

```text
-- west flash: using runner jlink
FATAL ERROR: required program JLinkExe not found; install it or add its location to PATH
```

The only way through was `-DBOARD_FLASH_RUNNER=pyocd` in the image's
`cmake_args`.

## Direction

`[board.flash]` takes a `runner` (and the image, or a bench entry, can
override it, since the probe is a property of the bench as much as of the
board), passed to `west flash --runner`.

## Acceptance

The mr_canhubk3 image flashes through pyocd with the runner stated in the
descriptor (or the bench), and no `cmake_args`.

## Fix

`[board.flash]` and `[image.<id>.flash]` take `runner`, the flash method's
own runner (`runner = "pyocd"` makes it `west flash --runner pyocd`), the
image's over the board's, and `--runner` over both. It reaches the plan as
`args.runner`, which the west runner already passes; beside a `command` it is
refused. The book's flash-a-real-board and add-a-board pages name it.
