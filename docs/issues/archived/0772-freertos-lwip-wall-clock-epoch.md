---
id: 772
title: "FreeRTOS/lwIP has no wall-clock epoch — the same consumer that drove the Zephyr one runs a FreeRTOS board too"
status: resolved
resolved: 2026-12-05
resolved_in: "the board wall-clock hook re-asked on an interval steps the stamp clock after an SNTP server step, asserted on every AN536 run"
type: enhancement
area: platform, boards
related: [issue-0758, phase-372, phase-292, phase-478]
---

**Home: [phase-478](../../roadmap/archived/phase-478-island-developer-experience-findings.md)** — re-homed 2026-10-12 from phase-385, which is archived.

## What is missing

`nros_platform_epoch_us()` (issue 0758 W1) is implemented on POSIX/NuttX
(`CLOCK_REALTIME`) and on Zephyr (SNTP, W2–W4). The FreeRTOS port returns `0` —
"this image has no wall clock" — so an image on that family stamps messages from
its boot epoch, and a peer that validates stamps rejects them.

That is the same defect the Zephyr work fixed, on the other family.

## The demand is named, and it is the same consumer

0758 was driven by the autoware-safety-island: it stamped control commands from
its boot epoch and Autoware's `vehicle_cmd_gate` rejected them as stale, so
autonomous mode could never actuate until ASI added SNTP consumer-side.

That island's Zephyr target is `fvp-aemv8r-smp` — but ASI is a consumer of the
FreeRTOS board too. `packages/boards/board-support.toml:101`, on
`nros-board-s32z270-freertos`:

> S32Z270 RTU Cortex-R52 (**ASI phase-4 W5.b consumer**). No matrix_platform:
> no witness exists for this board […]

So the FreeRTOS half is not speculative coverage. 0758's own closing note said
"no FreeRTOS consumer has asked" — that was read off the Zephyr side alone and
is wrong: the same consumer runs both, and will hit the same
rejected-stamps failure on the R52 board.

## The shape is NOT a port of the Zephyr code

Checked in 0758 (see its "FreeRTOS / lwIP checked" section) — copying the Zephyr
implementation by analogy will produce the wrong thing:

* **Available.** `third-party/freertos/lwip/src/apps/sntp/sntp.c` is vendored.
  Our build does not compile it: `nros-board-freertos/build.rs` carries an
  EXPLICIT lwIP source list (core, ipv4+igmp, api/sockets, netif, FreeRTOS
  `sys_arch`) with no `src/apps/*`. Adding it is one line plus `SNTP_*` defines
  in `lwipopts.h`.
* **Asynchronous, with no synchronous one-shot.** Zephyr's
  `sntp_simple(server, timeout, &ts)` BLOCKS and returns the time, which is why
  0758 W2 could acquire an offset inline at boot. lwIP has no such call —
  `grep -c 'sntp_simple\|sntp_request_sync'` on its `sntp.c` is 0. It is a
  background daemon (`sntp_setservername` + `sntp_init`, returning immediately)
  delivering time through a COMPILE-TIME macro the port defines:
  `SNTP_SET_SYSTEM_TIME(sec)`, or `SNTP_SET_SYSTEM_TIME_US(sec, us)` for the
  precision this ABI wants.

## What that costs, and the decision it forces

The ABI absorbs the asynchrony natively — the returns-0 sentinel already means
"not acquired yet", so `epoch_us()` answers 0 until the first callback and
non-zero after. Not stalling boot on a network round trip is arguably better
than Zephyr's blocking acquire.

What does NOT carry over is a GUARANTEE. On Zephyr the epoch is acquired between
netif-up and the first component (0758 W4), so no message is ever stamped
boot-relative. With lwIP the time lands whenever the daemon gets a reply, so
early messages carry boot-relative stamps and the clock flips mid-run — the
original ASI failure reappearing as a startup transient rather than a permanent
one. Whoever takes this must decide, and say so in the port's documentation:

* tolerate the opening window, or
* gate publishing on `epoch_us() != 0`, or
* block at boot for the first callback with a timeout, recovering Zephyr's
  guarantee at the cost of Zephyr's boot stall.

## Verification is hardware-only, and that is the real cost

`board-support.toml` calls S32Z270 a hardware-only board: "no emulator models
the S32Z270 RTU". There is no matrix_platform and no witness, and its
link-completeness is proven only by the workspace cmake lane.

So unlike the Zephyr half — which was proven end-to-end on native_sim against a
real NTP server, degraded path and success path both — this one cannot be
runtime-proven in CI as the tree stands. A `mps2-an385` lwIP image under QEMU
could prove the ACQUISITION path generically (it has lwIP and a slirp host), and
that is probably the honest bar: prove the mechanism where an emulator exists,
and leave the R52 board's proof to the consumer who has the hardware.

Do not let that gap turn into a cell that asserts a marker no CI image ever
prints.

## Acceptance

* `nros_platform_epoch_us()` returns absolute time on a FreeRTOS image once
  lwIP's SNTP has answered, and `0` before — verified by RUNNING an image, not
  by reading the port.
* The startup-window semantics above are chosen deliberately and documented in
  the port, not left for a consumer to discover at a `vehicle_cmd_gate`.
* No test asserts a marker that no CI-reachable image emits.

## Consumer evidence (ASI, 2026-11-16, GitHub #4005)

ASI is the consumer this issue waits for ([ASI](https://github.com/NEWSLabNTU/autoware-safety-island/blob/nano-ros/actuation_module/src/asi_common)):
`asi_common/src/platform/freertos/wall_clock.cpp` (290 lines) runs lwIP SNTP
plus newlib `_gettimeofday`, re-syncs every `ASI_SNTP_RESYNC_INTERVAL_S`, and
is started from the controller constructor (`ASI_FREERTOS_WALL_CLOCK`) because
the FreeRTOS entry never calls a network hook. It is used on the an536 (QEMU)
and S32Z270 FreeRTOS lanes. Re-acquisition (issue 0758) applies here as well.

## Consumer requirement (ASI, stated 2026-11-17)

ASI has stated what it needs from this issue:

- **What:** a wall-clock epoch on FreeRTOS, taken from SNTP. This is the
  FreeRTOS equivalent of Zephyr's `CONFIG_NROS_SNTP_EPOCH`, so that
  `nros_platform_epoch_us()` returns absolute time on a FreeRTOS image.
- **Why:** so ASI can delete its own `platform/freertos/wall_clock.cpp` (the
  290 lines described above) and take the epoch from nano-ros, as it already
  does on Zephyr.
- **ASI's acceptance:** after an SNTP step, `vehicle_cmd_gate` rejects no
  command as stale. That covers the first acquisition and every later
  re-sync, so the re-acquisition question above is part of the requirement,
  not an extra.
- **Priority:** not on ASI's critical path yet. ASI keeps its own
  implementation until this lands.

## Status against phase-582 (2026-11-27)

Checked against main and autoware-safety-island CI runs 45075448610
(nano-ros 9e9deb715f) and 45946528825 (0e4afce2fa).

**Met: first acquisition.** On the FreeRTOS AN536 lane,
`nros_platform_epoch_us()` returns absolute time once SNTP answers, verified
by running the image in both runs: `Stamp clock: absolute ... synced,
source 3`. The source is `board` (RFC-0141 D2): ASI's
`platform/freertos/board_wall_clock.cpp` answers the hook.

**User ruling (2026-11-27): the board hook is THE FreeRTOS answer.** On
FreeRTOS the supported wall-clock source is `source = "board"`, answered by
an SNTP task (or RTC, GNSS) the board or application owns. nano-ros does not
ship an lwIP SNTP client. ASI's `platform/freertos/board_wall_clock.cpp` is
the worked example. That retires the "lwIP's SNTP" wording in the
Acceptance above. The book's "Set the wall clock from the board" now states
the path and links the example.

**Closes on three things:**
1. A doc that states the board hook as the FreeRTOS path, with ASI's file
   as the worked example: the book page above (this change).
2. Issue 2866's board re-ask interval landing. The board source latches its
   first answer and is never asked again, so both runs report `steps 0`,
   while ASI's acceptance covers every later re-sync. It waits on the next
   release dispatch.
3. Evidence of a later re-sync once 2866 is in: after an SNTP server step on
   the AN536 lane (`sntp-server.py --step-after-seconds`), a stamp line after
   the next board re-ask shows the stepped epoch. (Revised 2026-12-05: the
   earlier criterion, a stamp line reporting `steps` above 0, cannot be met by
   design, because
   [RFC-0141 D2](../../design/0141-wall-clock-source.md) does not count a
   same-source board re-answer as a step. The ASI side builds the matching
   run.)

## Resolution (2026-12-05)

All three close criteria hold.

1. **The doc.** The book page states the board hook as the FreeRTOS path.
   Its worked example is autoware-safety-island
   `actuation_module/src/asi_common/src/platform/freertos/board_wall_clock.cpp`
   at `2f4e908`.
2. **The board re-ask interval** (issue 2866) landed in #4767.
3. **A later re-sync, by the amended criterion.**
   [RFC-0141 D2](../../design/0141-wall-clock-source.md) does not count a
   same-source re-answer as a step. ASI's CI showed it:
   - **The run:** 47498108573 (job 145605739046), at ASI commit `2f4e908`
     on nano-ros pin `f9328488ab`. All three lanes were green.
   - **The AN536 image:** it states `knobs.clock.source = "board"` and
     `board_resync_interval_ms = 2000`.
   - **The step:** `sntp-server.py` stepped +1000 s at 08:25:29.30.
   - **The re-sync:** `Stamp clock moved: +1000 s at cycle 481` at
     08:25:32.36, about 3 s later, through the board re-ask.

   `run-freertos-an536-ci.sh` now asserts that line on every run.

