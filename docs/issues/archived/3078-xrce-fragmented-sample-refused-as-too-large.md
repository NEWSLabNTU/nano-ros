---
id: 3078
title: "An XRCE sample larger than one stream slot is refused as MessageTooLarge when the reliable window is only part full"
status: resolved
type: bug
severity: medium
area: [rmw-xrce]
related: [issue-2978, issue-2576, phase-574]
found: 2026-12-02
resolved: 2026-12-02
---

## What happens

A sample that fits everything XRCE can carry (65,531 serialized bytes or less)
is sometimes refused at publish with `MessageTooLarge`, a verdict that says no
retry can ever succeed. It is a transient refusal: the reliable output window
still holds earlier samples the Agent has not acknowledged yet.

Measured with the `stress-xrce` bench on the native POSIX host, through the
SDK's Agent 2.4.3-nros1, with the stream sized to the wire (`transport_mtu`
4,096, `stream_history` 32, so a ~65 KB sample spans about 17 fragments of a
32-slot window), five samples 200 ms apart per run:

| build | size | runs with a refusal | refusals | how it surfaced |
| --- | --- | --- | --- | --- |
| d58cacb972 (before issue 2978's fixes) | 65,527 | 4 of 10 | 4 | `PublishFailed` |
| d58cacb972 | 65,531 | 6 of 10 | 7 | `PublishFailed` |
| issue 2978 branch, without this fix | 65,527 / 65,528 / 65,531 | 6 of 15 | 9 | `MessageTooLarge` |
| with this fix | 65,531 | 9 of 20 | 11 | `WouldBlock` |

So the defect predates issue 2978. Until 492cd6450d nros-node flattened every
publish error to `PublishFailed`, which hid which refusal it was; passing the
backend's own error up is what made the wrong `MessageTooLarge` visible. With a
window large enough never to fill (`stream_history` 512, the issue 2978
reproduction) it never appears.

## Why

`xrce_output_refusal` (`nros-rmw-xrce/src/session.c`, issue 2576) names a
refused write. It reported `WOULD_BLOCK` only when not even ONE slot past the
last acknowledgement was free, and `MESSAGE_TOO_LARGE` otherwise. But the
client writes a sample larger than one slot as fragments across several, and
refuses it when it does not fit the slots still free
(`uxr_prepare_reliable_buffer_to_write`: `length <= available_block_size *
free_slots`). A window with 1 to 16 free slots therefore refused a 17-fragment
sample, and the refusal was classified as permanent.

## Fix

The refusal is permanent only when the submessage would not fit the whole
window even with nothing in flight: `xrce_reliable_window_bytes` computes the
client's own capacity (per-slot size less its length word, less the message
header and a subheader per fragment, times the history), and
`xrce_output_refusal` now takes the WRITE_DATA payload length and returns
`MESSAGE_TOO_LARGE` only above it, `WOULD_BLOCK` otherwise. The publish paths
(raw and streamed) and the service request and reply paths all use it; the
service paths used to return a bare `ERROR` for either case.

`tests/session_lost.c` holds both sides of the boundary on the client itself:
on an empty window a submessage of exactly `xrce_reliable_window_bytes` is
written and one 4 bytes longer is refused as `MESSAGE_TOO_LARGE`; with one
small sample unacknowledged, a window-sized sample is refused as
`WOULD_BLOCK`. With the classifier forced back to `MESSAGE_TOO_LARGE`, both
`WOULD_BLOCK` cases fail (`just check rmw-xrce`, 2 checks).

## Seen alongside, not explained

In 2 of 26 runs at 65,531 bytes on the issue 2978 code (0 of 10 at the
same size and window on d58cacb972, and none at 65,000 or below), samples whose publish returned `Ok` were
never delivered and the window stayed full for the rest of the run (the later
publishes were refused). It did not recur in 10 runs with the Agent at `-v6`,
so there is no trace of it yet. It is not this misclassification: the refusals
in those runs were correct, the window really was full.
