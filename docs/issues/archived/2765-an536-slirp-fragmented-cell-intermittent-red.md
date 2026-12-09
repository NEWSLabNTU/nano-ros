---
id: 2765
title: "The AN536 Cyclone fragmented-sample live-peer cell went red twice on 2026-11-11 over slirp, where the NIC cannot drop a fragment; cause unknown"
status: migrated
type: bug
severity: low
area: [rmw, platform, testing]
related: [issue-0917, issue-0889, issue-2820]
found: 2026-11-20
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5768
---

## What happened

The live-peer lane runs
`pubsub_freertos_an536_cyclone_ros2_interop_e2e::nros_freertos_an536_cyclone_listener_keeps_receiving_a_fragmented_sample`
(mps3-an536 FreeRTOS, Cyclone, slirp, `-icount shift=auto`, a host ROS 2
publisher sending a 10,576-byte sample at 10 Hz) on fixtures it builds in the
same run. It failed twice on one day:

| run | date | head | verdict | host publisher sent | listener received |
| --- | --- | --- | --- | --- | --- |
| 42957501616 | 2026-11-11 | eb248aec9f | FAIL (9.6 s) | 32 | 0 |
| 42978245897 | 2026-11-11 | 684011c5be | FAIL (77.7 s) | 750 | 0 |

Both are the binary shape: the guest reports `Network ready` and its stack and
heap peaks, and no sample arrives at all. Neither run retried the cell.

## Since then

The cell did not run on 2026-11-12 or 2026-11-13. From 2026-11-14 to
2026-11-20 it passed on the first try in seven runs in a row (43555266126,
43675564346, 43802612787, 44015390025, 44235514551, 44456527279, 44672701128;
77-90 s each). It was never reproduced solo on a workstation.

## 2026-11-21: red again, with a different shape and a known cause

Run 44864729982 (head 3b6959ca7f) failed this cell with `1 received of 751
sent`, and `..._keeps_up_with_a_line_rate_burst` in the same run delivered
`1 of the 380` samples. One sample then silence is not the 2026-11-11 shape
(none at all). That head carries 6229085857, which made every image serve
the parameter services, and not be27dad878 (#4589), which removed the four
64 KiB stack frames in Cyclone's service path that those services reach on
this board (issue 2820). The 2026-11-11 heads carry neither, so the frames
were not on their path and are not their cause.

The next run, 44983865499 (head 94a190df4e, which has #4589), passed every
AN536 Cyclone cell, this one in 78.1 s. So the 2026-11-21 red is issue
2820's, and this issue's own cause is still unknown and still unseen since
2026-11-11.

## Why this is not issue 0917

Issue 0917 was a late RX drain losing the tail of a fragment burst at the
NIC. That cannot happen on this cell: the pinned QEMU's LAN9118 model
back-pressures a full RX FIFO instead of dropping a frame, so over slirp a
late drain costs latency and never a fragment. Issue 0917's lane only shows
the drop through a paced relay that puts the overflow back. Whatever lost
every sample on 2026-11-11 sits elsewhere: discovery, the reader's
reassembly or history, or the host side.

## Not this issue

The island's freshness residual above lwIP (the executor's take rate on an
emulated Cortex-R52 under a fragmented stream) is issue 0889.

## Direction

Watch the cell. If it goes red again, keep the run's artifacts. The 9.6 s
failure ended early, which points at discovery or matching rather than
reassembly. Capture the guest console, a Cyclone discovery trace on the host
peer, and a pcap of the slirp side, then decide between discovery and
reassembly. Close this as not reproduced if the cell stays green through
2026-12-20.

## No recurrence (2026-11-24)

The failed runs among the last 15 of `run-matrix`, `host-tests`, `live-peer`
and `nightly` (12 failed runs, 2026-11-14 to 2026-11-23, read with
`gh run view --log-failed`) were scanned for this cell:

- The `run-matrix` hits (7 lines, `FAIL [0.004-0.008s]`) are `[SKIPPED:lane]`
  panics in a bare nextest run: the cell is out of that lane, so it was never
  run there. They are not reds.
- The only real failure is live-peer 44864729982 on 2026-11-21, already
  attributed above to issue 2820, which #4589 fixed.
- The cell passed in every live-peer run since, including the scheduled
  45324656188 on 2026-11-24.

The 2026-11-11 shape (no sample at all) has not been seen since 2026-11-11.
The close rule above stands: not reproduced if green through 2026-12-20.

## Still no recurrence (2026-11-25)

The cell is lane-skipped in run-matrix, so its evidence is the live-peer
board lane: green in 45394588495 (2026-11-24, the final proof run of #4781). No red of either
shape since 2026-11-11 (the 2026-11-21 one being issue 2820's). The close
rule stands.

## Neither issue 2950 nor 2941 explains it (2026-11-28)

Checked because both touch the slirp and connect paths:
- **Issue 2950** bounds a zenoh TCP connect. This cell is Cyclone DDS
  (UDP, no router), so it makes no zenoh TCP connect at all.
- **Issue 2941** is a slirp address stated on a native_sim image. This
  cell is mps3-an536 under QEMU, where `10.0.2.2` is the right host address.

The live-peer evidence still shows no recurrence. Of the last 12 live-peer
runs (2026-11-24 to 2026-11-27), the only red is 45596621496 (2026-11-25),
and its one failure is the XRCE cell
`xrce_a_peer_leaving_fires_the_graph_change_guard`, not this one. This cell
passed in 45868139877, 45946078598 and 46011729927 (78-79 s each). The
close rule stands.


## Not reproduced solo, 20 of 20 (2026-12-01)

Run locally on host 139, with no runner dispatch, at main `571b71e691`. The
row `workspace-cpp-mps3-an536-freertos-slirp-bulk` was built fresh, then the
cell
`nros_freertos_an536_cyclone_listener_keeps_receiving_a_fragmented_sample`
ran 20 times in a row, alone, with the host's load average at 16 to 20
throughout.

All 20 passed, in 77 to 171 s each (about 72 s of delivery). Received of
sent, per run:

| run | received / sent | run | received / sent |
| --- | --- | --- | --- |
| 1 | 706 / 747 | 11 | 725 / 752 |
| 2 | 716 / 750 | 12 | 725 / 752 |
| 3 | 721 / 748 | 13 | 725 / 752 |
| 4 | 725 / 751 | 14 | 725 / 751 |
| 5 | 725 / 751 | 15 | 711 / 750 |
| 6 | 725 / 750 | 16 | 725 / 752 |
| 7 | 723 / 750 | 17 | 717 / 751 |
| 8 | 717 / 747 | 18 | 721 / 747 |
| 9 | 724 / 751 | 19 | 716 / 751 |
| 10 | 725 / 751 | 20 | 717 / 746 |

Every run's received samples are one contiguous run of sequence numbers
(count = last seq - first seq + 1, in all 20). The samples not received are
only these:

- the head, sent before the reader had matched (the first one received was
  seq 20 to 35);
- the 5 or 6 still in flight when the test's window closed.

No run lost a sample mid-stream, and none showed the 2026-11-11 shape (no
sample at all). With no red, there was no console, discovery trace or pcap
to keep.

Classification: not reproducible on a workstation, with no evidence of a
code fault. That is consistent with something on the runner, or a one-off
discovery miss, on 2026-11-11. The close rule stands: not reproduced if the
cell stays green through 2026-12-20.
