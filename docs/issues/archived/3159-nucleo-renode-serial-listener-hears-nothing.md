---
id: 3159
title: "The Nucleo-F767ZI Renode twin publishes twice and goes quiet: the host listener hears nothing over the serial link"
status: migrated
type: bug
severity: high
area: [zephyr, testing, rmw-zenoh]
related: [phase-593, issue-3145, issue-2790]
found: 2026-12-08
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5797
---

## Seen

Tier 2 on main `7f69fab59b` (run-matrix run 48001059811, job "tier 2 (1-wise
matrix)"): `zephyr_renode_twin::zephyr_nucleo_renode_c_zenoh_serial_pubsub_e2e`
failed in the lane, and failed again when re-run solo (127 s), so the lane's
triage calls it a DEFECT, not a flake.

Zephyr leaves had not built on the runners since 2026-12-04, so this is the
cell's first run in about four days, and the range of suspect commits is wide.

## What the run shows

The image boots and the talker starts:

```
*** Booting Zephyr OS build v3.7.2 ***
nros: heap arena 272960 bytes at 0x2003d5c0 (the rest of RAM; floor 114688)
Publishing: 'Hello World: 1'
nros: heap peak 28128 of 273472 bytes (245344 free at the peak) ...
[00:00:01.035,000] <inf> nros: ... arena larger than needed: 48/6208 bytes claimed at first spin ...
Publishing: 'Hello World: 2'
```

Then nothing more. Over the 120 s listen budget the console shows only two
publishes, with the guest clock at about 1.0 s, and the host listener
(native Rust, `tcp/127.0.0.1:9900` through `rmw_zenohd`, which also holds the
twin's serial pty) hears no sample. The listener's own log is clean: session
open, `/chatter` subscribed, ready.

The talker publishes once a second, so the guest stopped publishing, and
most likely stopped running, about one second in. The console printed no
fault.

Renode's log has one oddity, about a second after `twin: Machine started`:

```
[INFO] Got exception when reading from socket: System.IO.IOException: Unable to read data
from the transport connection: Connection reset by peer.
```

This is probably the harness's monitor connection closing after `start`,
but nothing in the log says which socket it was.

The arena is 272,960 B. ce4e4fedb4's Renode boot on 241 measured 271,616 B,
so the statics shrank by 1,344 B between the two builds.

## Suspects (not yet measured)

- **601f476186 (issue 3145)** moved `stacks_in_dtcm` from the board's
  `prj.conf` (`CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM=y`) to `[knobs.zephyr]
  stacks_in_dtcm = true` in `nros-board.toml`. Before it, phase-581 W9 made
  that `prj.conf` line a refused registry symbol, so between W9 and this
  commit no image on the board configured at all. The intended placement is
  the same as at the last pass. What has not been checked is that the
  rendered Kconfig (`NROS_ZEPHYR_STACKS_IN_DTCM`, and
  `NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM` through its default) matches what
  the old `prj.conf` produced at the last tier-2 build, or that nothing else moved into DTCM.
- **ce4e4fedb4 (phase-593 W5)**, the rest-of-RAM heap. The boot line shows
  the arena starting at the first byte after the statics (`0x2003d5c0`).
  Whether anything else expects that span free has not been checked. 241 is
  second eyes on this part.
- **phase-581 W9 (4a5207a8c9 .. 58795df120)**, which folded the hand-written
  `zephyr/Kconfig` settings into registry rows, including the serial link,
  its RX/TX rings, `NROS_ZENOH_SERIAL_TCM` and `NROS_ZENOH_SERIAL_UART_ASYNC`.
  The symbols' defaults and dependencies read the same before and after; the
  rendered `.config` of this image has not been compared.
- **f9c2bc11f3 (phase-563 W2)**, matched-only wire publish. It is opt-in per
  image, and this image does not opt in, so it is unlikely.

## Next step

These need a build with the Zephyr workspace, Renode and disk. Host 142 is
below its disk floor for this work.

1. Rebuild `build-nucleo-f767zi-c-talker-serial` at `7f69fab59b` and keep its
   Zephyr `.config` (in the leaf's build directory). Diff the `CONFIG_NROS_*`, `CONFIG_UART_*` and
   `CONFIG_*DTCM*`/`*TCM*` lines against the same leaf built at the last
   passing commit (2026-12-04).
2. Boot it in the twin with the Renode monitor attached, and read the PC, and
   any fault, once the console goes quiet. That tells a hang from a fault.
3. Rerun with `[image.nucleo_serial.knobs.zephyr] stacks_in_dtcm = false`,
   which separates 601f476186 from the rest.
4. Keep the router's serial-side log (`ROUTER_SESSION_LOG_FILTER`) for the
   run, so it is clear whether any frame after the session open reached the
   router.

## Acceptance

The cell passes in tier 2 and solo, with the cause named here. If a
placement or knob default caused it, the fix also carries a check that
catches the same placement on this board without booting it.
