---
id: 3155
title: "On the FVP tap images, output stamps are 1.1-1.35 s stale from boot until the first re-sync, because the boot SNTP exchange is not delay-compensated"
status: migrated
type: bug
severity: low
area: [zephyr, platform, clock]
related: [rfc-0141, 3012, 3013, phase-595]
found: 2026-11-30
reporter: "the safety island's session (asi 175), nros12 blocker review B57"
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5795
---
## What happens

On the safety island's Arm FVP tap images, the age of a controller output's
timestamp is 1.1-1.35 s from boot until the first answer to the board's
wall-clock re-sync, which arrives 2.4-3.1 s (host time) after boot. After
that first re-sync the age stays under 0.45 s on a slow guest (420.8 ms in
ASI run 46395883685 attempt 1, 343.9 ms in 46702151597) and under 0.05 s on a
fast one.

Ruled out during the nros12 review (2026-11-30 and 12-01):

- not issue 3012's change: `fa8edf71d7` was cleared;
- not the re-sync interval: 1 s was tried and dropped; it stays 2000 ms.

The user ruled it not an nros12 blocker, to be filed after the release. The
island masks it today: its commit `ff2ddd9` exempts the boot window in
`actuation_module/test/run-fvp-tap-resync.sh`. That exemption's comment
points here.

## Why

As reported: the boot SNTP exchange gets no compensation for its
request/response delay. On a slow FVP guest that delay is over a second, and
the clock stays that far behind until the first re-sync answer
(RFC-0141 D5) corrects it. Not yet re-read in the code: which SNTP path the
boot exchange takes, and what the re-sync does differently.

## What a fix needs

1. Delay compensation for the boot exchange: the NTP offset from origin,
   receive, transmit and destination times, not the transmit time alone.
2. A shorter gap before the first re-sync while no clock rate is known yet,
   so a residual boot error lasts a fraction of the 2000 ms interval.

Issue 3013 (rate discipline between answers) is the neighbouring change in
the same code. This one is about the first answer's offset, not the rate
between answers, so it is filed on its own.
