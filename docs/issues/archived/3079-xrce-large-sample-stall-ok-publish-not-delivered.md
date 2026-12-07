---
id: 3079
title: "XRCE samples near 64 KiB sometimes publish Ok and are never delivered, and the reliable window stays full for the rest of the run"
status: duplicate
duplicate_of: 2978
type: bug
severity: high
area: [rmw-xrce]
related: [issue-2978, issue-3078, phase-574]
found: 2026-12-02
---
**Duplicate of [issue 2978](../2978-xrce-sample-over-64k-delivered-truncated.md)** (2026-12-07): folded there when the issues
were reconciled before the move to GitHub. The text below is kept as filed.


## What happens

On the phase-574 `stress-xrce` bench, a talker publishes five samples of
65,531 serialized bytes (the most XRCE carries) 200 ms apart. In some runs
the first publishes return `Ok`, the listener never receives any of them,
and the talker's reliable output window never drains: every later publish
in that run is refused (`MessageTooLarge` before issue 3078's fix,
`WouldBlock` after it, both correct for a full window). The listener reports
nothing for 30 s. No error reaches the listener, and the talker was told
`Ok`, so the loss is silent.

## Measured

Native POSIX host 139, the SDK's Agent 2.4.3-nros1, one Agent per run on a
private port, `transport_mtu` 4,096, `stream_history` 32 (so a 65,531-byte
sample spans about 17 fragments of a 32-slot window),
`subscriber_buffer_bytes` 65,531, listener started 2 s before the talker:

| build | size | runs | stalled | in the stalled runs |
| --- | --- | --- | --- | --- |
| issue 2978 branch, before issue 3078's fix | 65,531 | 6 | 1 | 3 `Ok`, 0 received, 2 refused |
| with issue 3078's fix, Agent without a log | 65,531 | 10 | 1 | 3 `Ok`, 0 received, 2 `WouldBlock` |
| with issue 3078's fix, Agent at `-v6` | 65,531 | 10 | 0 | |
| d58cacb972 (before issue 2978's fixes), same window | 65,531 | 10 | 0 | |
| d58cacb972, `stream_history` 512 | 65,531 | 3 | 0 | |
| issue 2978 branch, both builds | 65,000 | 16 | 1 (below) | |
| any build | 16,000 to 65,528 | 32 | 0 | (one more run's listener failed session open 1 s after the Agent started, and is not counted) |

So 2 of 26 runs at 65,531 bytes on the issue 2978 code, 0 of 13 on the code
before it. That is too few to say the issue 2978 changes caused it: the
difference between the two builds on this path is the publish-side length
check, which refuses nothing at 65,531. With the Agent logging at `-v6` it
did not recur in 10 runs, which may be the log's own timing; there is no
trace of a stalled run yet.

**One run at 65,000 bytes may be the same class.** On the issue 2978 branch
before issue 3078's fix, five publishes returned `Ok` and the listener
received none in 30 s; it did not recur in 15 more runs at that size. The
listener printed `Ready: listening` 2 s before the talker started, so a
publish before the reader matched is possible, and nothing the run left can
tell that from a stall: the talker's window was not probed (no refusals
followed, since all five publishes fit). It is listed here rather than as a
separate issue because it is the same symptom (`Ok`, never delivered) at the
same size band.

## Where to look

- Whether the Agent ever acknowledged the stalled fragments: the talker's
  window staying full means no ACKNACK advanced `last_acknown`. The Agent at
  `-v6` (or a pcap of the UDP port) during a stalled run would say whether
  the fragments reached it.
- The client's fragmented write at the window edge
  (`uxr_prepare_reliable_buffer_to_write`, the `buffer_size + SUBHEADER_SIZE
  >= buffer_capacity` branch), at exactly the largest sample.
- The Agent's reassembly of a 65,535-byte submessage (subheader included),
  the largest its 16-bit count can hold.

## Reproduce

```
# stress-xrce built with the sizing in the table
NROS_XRCE_TRANSPORT_MTU=4096 NROS_XRCE_CUSTOM_TRANSPORT_MTU=4096 \
NROS_XRCE_STREAM_HISTORY=32 NROS_XRCE_SUBSCRIBER_BUFFER_BYTES=65531 \
NROS_XRCE_SUBSCRIBER_RING_DEPTH=2 NROS_PARAMS_SERVICE_INBOX_BYTES=8192 cargo build --release
MicroXRCEAgent udp4 -p 2919 &
XRCE_AGENT_ADDR=127.0.0.1:2919 MODE=listener PAYLOAD_SIZE=65531 EXPECTED_COUNT=5 ./target/release/xrce-stress-test &
sleep 2
XRCE_AGENT_ADDR=127.0.0.1:2919 MODE=talker PAYLOAD_SIZE=65531 PUBLISH_COUNT=5 PUBLISH_INTERVAL_MS=200 \
  ./target/release/xrce-stress-test
# repeat; about 1 run in 13 shows "Published" lines and RECV_DONE: received=0
```
