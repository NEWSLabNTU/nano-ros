---
id: 3047
title: "`nros flash --monitor` opens the console after the flasher exits, so a board's boot lines are lost and a boot-time `expect` never matches"
status: resolved
type: bug
severity: medium
area: [cli, flash, test]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/flash-monitor-batch"
---

## What happens

On a board whose console is a separate UART (here an FT232 at 115200 beside
an MCU-LINK probe), `nros flash --monitor`, and so `nros test --board`, opens
the console only after the flasher has exited. The flasher's post-flash reset
has already run the image by then, so everything the image prints at boot is
gone. Measured by NXP 175 on an MR-CANHUBK344 (mr_canhubk3/s32k344, Zephyr
3.7.2, pyocd), main 79cc597954:

```text
nros monitor: timed out after 30.0 s without `Booting Zephyr OS`
```

The console was live: the same run shows the image's later `nros: heap peak
…` line. A test can therefore grade only lines printed after the console
opened, and whether a line makes it depends on how long the flasher takes
after its reset.

## Direction

Open the console before flashing, or reset the target after the console is
attached (a runner reset, or the flasher's own `--reset` after attach), so
the whole boot is captured. Whichever is chosen, a board with a separate
console sees its first line.

## Acceptance

On a board with a separate UART console, `expect = ["Booting Zephyr OS"]`
passes under `nros test --board`.

## Fix

`nros flash --monitor` derives the order from the tool that programs the
target (`flash_runner_of`: west's runner from the plan or the build's
`zephyr/runners.yaml`, or the flash method). A debug-probe runner (jlink,
pyocd, openocd, linkserver, probe-rs, nrfjprog, nrfutil,
stm32cubeprogrammer, nxp_s32dbg; `nros_extension::flash_runner`) cannot
need the console's port, so the console opens first: its runner and capture
start at once, and the grading is held behind a gate the flash opens or
shuts (`run_exec::execute_report_gated`). A line printed during the flash is
graded when it ends, and `--timeout` counts from then. Any other flasher
keeps flash-then-console and says boot lines may be missing. The serial
runner reopens a console whose port goes away and comes back at the same
path (a probe re-enumerating during the flash), for up to `reconnect_secs`
(8 s, or 30 s for a console opened before a flash).

Tests: a fake probe runner whose flash waits for the console proves the
order, and a banner printed mid-flash passes with a timeout shorter than the
flash; the serial runner reopens a pty that goes away behind a by-id-style
link. The acceptance above, on the MR-CANHUBK344, is asked of NXP 175.
