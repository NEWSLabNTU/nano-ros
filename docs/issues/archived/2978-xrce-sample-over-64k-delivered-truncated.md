---
id: 2978
title: "An XRCE sample of 64 KiB or more publishes without error and is lost, or delivered cut to its size modulo 65536"
status: migrated
type: bug
severity: high
area: [rmw-xrce]
related: [phase-556, phase-574, phase-590]
found: 2026-11-26
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5776
---

**Remaining (2026-12-05):** the items under "What is still open"; the Agent fork's drop is pinned (18c001fa3d, 9092fb58a4).

## What happened

Phase 574 W2 ran the `stress-xrce` bench
(`packages/testing/nros-bench/stress-xrce`) on the native POSIX host, through the SDK store's Micro XRCE-DDS Agent 2.4.3.
The image was sized so the reliable stream and the subscriber's ring entry
both hold the sample: `transport_mtu` 4096, `stream_history` 512,
`subscriber_buffer_bytes` 1 MiB + 1024. Five samples per size, every byte
checked. The sizes from 64,000 bytes up were run two or three times each with
the same result, except that one of three 64,000-byte runs received nothing:

| data bytes | publish | receive |
| --- | --- | --- |
| 32,768 to 65,400 | 5 sent | 5 valid |
| 65,535 | 5 sent | none, and the listener hangs at `close` |
| 65,536 | 5 sent | none |
| 70,000 | 5 sent | 5 received, **all 4,464 bytes long**, reported as success |

4,464 is 70,000 mod 65,536. The subscriber took a sample of the wrong size
with no error, so the application's own decoder is the only thing that can
notice. Every publish returned `Ok`.

## Why

A sample travels as one XRCE DATA submessage, and a submessage's length is a
16-bit field on the wire (the client's `uxrOnTopicFunc` takes
`uint16_t length`; `read_submessage_format` in the client's `session.c` reads
it as `uint16_t`). The reliable stream fragments and reassembles the
submessage, but the length inside it still wraps. So no MTU, stream history
or buffer size carries 64 KiB over XRCE; the limit is the protocol's.

`nros-rmw-xrce` does not know this limit. The publish path accepts any size
the stream window holds, and the receive path (`xrce_topic_callback`,
`xrce_stage_inbound`) trusts the 16-bit length it is given.

## What a fix needs

- Publish: refuse a sample whose DATA submessage would exceed the 16-bit
  length, with `MessageTooLarge`, before anything is written.
- Build: refuse a `subscriber_buffer_bytes` (or service buffer) above the
  same limit, since no sample can fill it.
- Receive: where the reassembled buffer holds more bytes than the 16-bit
  length says, report `MessageTooLarge` instead of staging a cut sample. A
  sample relayed by the Agent from a DDS publisher reaches this path with no
  nano-ros publisher to refuse it.
- A regression cell in the large-message test: a 70,000-byte sample is
  refused at publish, and no cut sample is ever taken.

The 65,535-byte case (nothing received and a hang at close) is in the same
range and is checked by the same cell.

## Progress (2026-11-26)

**Fixed: a nano-ros sender refuses.** Every WRITE_DATA the backend sends now
goes through one of four checked writers in `nros-rmw-xrce/src/session.c`
(`xrce_write_topic`, `xrce_write_request`, `xrce_write_reply`,
`xrce_prepare_topic_stream`). Each returns `MESSAGE_TOO_LARGE` for a body the
16-bit length cannot state, before anything is written. That covers publish
(raw and streamed), service request and reply, the action messages (which
travel as those), and the graph sample. A test in `nros-rmw-xrce-cffi`
(`write_data_writers.rs`) refuses a direct call to the client's writer
anywhere else, so a new send path cannot skip the check. `nros-node` used to
flatten every publish error to `PublishFailed`; it now passes the backend's
own error up, so the Rust caller sees `MessageTooLarge`. The C surface maps
it to `RCLC_RET_FULL` and C++ to `NROS_CPP_RET_FULL`, as for any
`MessageTooLarge`.

Measured with the large-message probe on an image whose stream window
(8 KiB MTU x 16) is wider than 64 KiB, so only the length check can refuse:
64 KiB and 70,000-byte publishes return `MessageTooLarge`, three of three,
and 16 KiB still delivers intact. The cells are in `packages/testing/nros-tests/tests/large_msg.rs`
(`xrce_sample_over_the_write_data_length_is_refused_at_publish`,
`large_message_is_delivered_intact_on_the_host::xrce_16k`).

**Still open: a sample the Agent relays from a DDS publisher.** A ROS 2
node on DDS can publish a sample over 64 KiB; the Agent writes it with a
wrapped length and the client hands nano-ros the cut sample. The receive
callback cannot tell a wrapped length from a short sample: its buffer runs
past the submessage (several submessages share one message) and a
fragmented sample is read through a callback. This needs the Agent's side
of the fix below, or a check against the type's own serialized size.

**Real messages that cross the limit.** A `vision_msgs/Detection2DArray`
costs 440 B per detection (25 B base), so more than about 148 detections
exceeds 65,400 bytes; `mgonzs13/yolo_ros`'s `max_det` default is 300
(132,025 B). A `yolo_msgs/DetectionArray` (about 192 B each) crosses only
above about 340 detections. Measured with rclpy `serialize_message` on
Humble; `yolo_msgs` computed from its 4.7.1 `.msg` files. See phase 574 W1.

**Carrying samples past 64 KiB (not done).** The upstream client has
`UCLIENT_TWEAK_XRCE_WRITE_LIMIT`: on its fragmented path
(`uxr_prepare_output_stream_fragmented`) a WRITE_DATA longer than 65,535
bytes is sent with length 0, which the Agent reads as "to the end of the
reassembled message". The backend uses neither that path nor the flag, and
whether the 2.4.3 Agent honours length 0 in both directions is unmeasured.
That is the route to XRCE samples above 64 KiB; the refusal comes first.

The listener in the measurements above also hung at `close` after a run in
which nothing arrived (65,400 and 65,535 bytes against a 17 KiB receive
buffer); not investigated here.

## A relayed sample wedges the Agent (2026-11-27)

The "still open" case above was measured on host 241. A ROS 2 publisher on DDS
(rclpy, `rmw_cyclonedds_cpp`, raw CDR samples on a `std_msgs/Int32` topic) was
relayed by the SDK store's Agent 2.4.3 to the `stress-xrce` listener at main
`5067703e37`, built with the settings in Reproduce below. Five samples per size:

| data bytes | listener |
| --- | --- |
| 16,000 | 5 received, 16,004 bytes each (whole, with the 4-byte CDR header) |
| 65,000 | 5 received, 65,004 bytes each |
| 65,531, 65,532 | none |
| 70,000, 140,000 | none |

**No cut sample reaches nano-ros.** Its receive path never sees a wrapped
length, because the sample never leaves the Agent:

- The Agent's reliable output stream fragments an oversized submessage in
  `ReliableOutputStream::push_submessage`
  (`include/uxr/agent/client/session/stream/OutputStream.hpp`). It counts the
  bytes sent so far in a `uint16_t serialized_size` and loops while
  `serialized_size < submessage_size`. Above 65,535 bytes the counter wraps,
  so the loop does not end where it should. The submessage header's own
  length is also cast to `uint16_t` there.
- The threshold fits: a data payload of 65,531 bytes is a 65,539-byte DATA
  submessage (4-byte subheader, 4-byte object request), the first over 65,535.
- **The Agent then stops serving that client.** Samples of 1,000, 70,000,
  1,000 bytes: the first arrived, and nothing after it did, the small ones
  included. The Agent process sat at about 300 MiB resident and 55 to 71 % of
  a core until it was killed.

So one oversized sample from any DDS publisher on a relayed topic cuts off
every XRCE client of that Agent session, and costs the Agent host a core.
That is worse than the cut sample this issue was filed for, and it is
upstream's: eProsima's `master` and `develop` have the same `uint16_t`
counter (checked 2026-11-27; the latest release is v3.0.2).

**What a fix needs now.**
- The Agent: refuse a DATA submessage whose serialized size exceeds 65,535
  bytes, dropping that sample with a log line, instead of fragmenting it. That
  is a patch on the SDK's Agent build, a new Agent release in the SDK index,
  and a report upstream.
- The nano-ros receive-side check this issue asked for can never fire with
  this Agent. It would matter only for an Agent that fragments correctly and
  still wraps the header length.

## The boundary, end to end (2026-12-01)

**The usable limit is 4 bytes below the 16-bit field.** The Agent forwards a
sample to a subscribing client through its reliable output stream, whose
fragmenter counts the DATA submessage together with its 4-byte subheader in a
`uint16_t` (`ReliableOutputStream::push_submessage`). Measured with the
large-message probe through the SDK's Agent 2.4.3-nros1, three samples each:

| serialized sample | publish | listener | Agent after |
| --- | --- | --- | --- |
| 65,531 bytes | 3 sent | 3 received, every byte valid | idle |
| 65,532 bytes | 3 sent | none | 82 % of a core, 516 MB resident |

So the publish-side check written on 2026-11-26 (body up to 65,531 bytes,
a 65,535-byte serialized sample) still let a sample through that wedges the
Agent. It now counts the subheader too: a sample or request carries at most
65,531 serialized bytes, a reply 65,507. One byte more is `MessageTooLarge`.

**What changed.**
- `xrce_write_data_fits` counts the 4-byte subheader; the unit table in
  `packages/rmw/xrce/nros-rmw-xrce/tests/smoke.c` moves with it (65,527-byte body fits, 65,528 does not, and
  65,531 is kept as the case that fits the field and still wedges the Agent).
- The build refuses a receive buffer no sample can fill: a subscriber or
  service-request entry above 65,531 bytes, a reply entry above 65,507, each
  `#error` naming the knob to lower (`internal.h`, so every build road). The
  cargo lane's derivation clamps a declared bound above that to the same
  numbers instead, since a type whose bound is larger still has samples the
  wire carries.
- `packages/testing/nros-tests/tests/large_msg.rs` has both sides of the boundary on one image:
  `xrce_largest_sample` delivers a 65,531-byte serialized sample intact, and
  the refusal cells cover 65,532 and 65,533 bytes beside 64 KiB and 70,000.
  The probe image now states `custom_transport_mtu`, which is the MTU the
  receive window is counted in: left at 4,096, its window was 64 KiB rather
  than the 128 KiB its comment claimed, and the largest sample needs 17
  fragments of 16.

**The hang at close is the session delete, and it is bounded.** The listener
that "hung at close" after receiving nothing was waiting on
`uxr_delete_session` against the wedged Agent: 10 attempts 1,000 ms apart
(`UCLIENT_MAX_SESSION_CONNECTION_ATTEMPTS`, `..._INTERVAL`). Measured against
an Agent stopped with SIGSTOP: the listener's loop ended at 5.2 s and the
process exited 0 at 15.3 s, 10.1 s later. A healthy Agent answers the delete
at once.

**Still open: a relayed DDS sample of 65,532 to 65,535 bytes.** Our Agent
fork's drop (4c92c06) tests the DATA payload's size against 65,535, without
the subheader its own fragmenter counts, so a DDS publisher's sample in that
4-byte band still wedges the Agent. The fork needs the same 4 bytes, and a new
Agent release in the SDK index; nano-ros's own publishers can no longer send
one.

The fork's patch, ready for the `nano-ros-2.4.3` line on top of 4c92c06 (and
cherry-picked to `nano-ros-2.4.2`, which carries the same check). It counts
the subheader with the same expression `push_submessage` uses. Checked with
`git apply --check` against 4c92c06; not yet built. A DDS publisher's sample
of 65,532 bytes is the case that shows it: dropped with the log line, the
small samples after it still delivered, as
`an_oversized_relayed_sample_is_dropped_and_the_stream_goes_on` asserts at
70,000.

```diff
diff --git a/src/cpp/processor/Processor.cpp b/src/cpp/processor/Processor.cpp
index 01fca37..d2a25c8 100644
--- a/src/cpp/processor/Processor.cpp
+++ b/src/cpp/processor/Processor.cpp
@@ -838,12 +838,16 @@ bool Processor<EndPoint>::read_data_callback(
      * nothing else from this session. Drop the sample instead, say so on
      * stderr (whatever the logger profile), and report it as handled so the
      * reader moves on to the next one. */
-    const size_t submessage_size = data_payload.getCdrSerializedSize();
+    /* The reliable stream counts the submessage together with its 4-byte
+     * subheader, so that sum is what must fit 16 bits: a payload of 65,532 to
+     * 65,535 bytes fits the length field and still wraps the fragmenter. */
+    const size_t submessage_size = data_payload.getCdrSerializedSize()
+            + dds::xrce::SubmessageHeader().getCdrSerializedSize();
     if (submessage_size > UINT16_MAX)
     {
         std::fprintf(stderr,
-                "[xrce-agent] dropped a sample for client 0x%08X: its DATA submessage is %zu bytes, "
-                "over the 65535 a submessage length can state\n",
+                "[xrce-agent] dropped a sample for client 0x%08X: its DATA submessage is %zu bytes "
+                "with its subheader, over the 65535 the reliable stream can count\n",
                 static_cast<unsigned>(conversion::clientkey_to_raw(cb_args.client_key)),
                 submessage_size);
         return true;
```

## The bench, before and after (2026-12-02)

The phase-574 `stress-xrce` bench on the native POSIX host, through the SDK's
Agent 2.4.3-nros1, five samples 200 ms apart per run. "Before" is d58cacb972,
the commit ahead of this issue's first fix, built with the reproduction's
sizing below (1 MiB subscriber entry, `stream_history` 512). "After" is this
issue's branch, built with the sizing that is now the most a build accepts
(`subscriber_buffer_bytes` 65,531, `stream_history` 32, MTU 4,096).

| serialized sample | before | after |
| --- | --- | --- |
| 16,000 | 5 of 5 valid | 5 of 5 valid, 5 runs (a first run started 1 s after the Agent, and its listener failed session open; with 2 s, none did) |
| 65,000 | 5 of 5 valid | 5 of 5 valid in 15 of 16 runs; 0 in one (below) |
| 65,527 / 65,528 / 65,531 | 5 of 5 valid | every `Ok` publish delivered valid, except the stall below |
| 65,532 | 0 received, the Agent at 88.9 % of a core, 3 of 3 runs | refused at publish (`MessageTooLarge`) 3 of 3; nothing received, the Agent idle |
| 70,000 | 5 received, **all cut to 4,464 bytes**, every publish `Ok` | refused at publish (`MessageTooLarge`); nothing received |

And the "before" sizing is now refused at BUILD:
`#error "XRCE_SUBSCRIBER_BUFFER_SIZE is above 65531 bytes, the largest sample XRCE carries ..."`.

No run, before or after, took a cut sample after this issue's fixes. Three
things the bench showed beside that:

- **A fitting sample refused as too large.** At 65,527 to 65,531 bytes, about
  1 publish in 15 returned `MessageTooLarge` on the after build. The window
  was only part full, so the refusal was transient: issue
  [3078](archived/3078-xrce-fragmented-sample-refused-as-too-large.md), which
  predates this issue (it read `PublishFailed` before 492cd6450d stopped
  nros-node flattening publish errors) and is fixed on this branch: those
  refusals are `WouldBlock` now.
- **A stall at 65,531 bytes**, 2 of 26 runs: three `Ok` publishes never
  delivered and the window stayed full. It did not recur in 10 runs with the
  Agent at `-v6`. Filed as
  [issue 3079](archived/3079-xrce-large-sample-stall-ok-publish-not-delivered.md)
  and now folded in below ("Folded in: issue 3079"), which also records one 65,000-byte run that received none of 5 `Ok`
  publishes and did not recur in 15 more.

## What is still open

A sample a **DDS** publisher relays through the Agent, of 65,532 to 65,535
bytes, still wedges it: the fork's drop tests the payload without the 4-byte
subheader its own fragmenter counts. The fork patch is in "Still open: a
relayed DDS sample" above. It needs a commit on the fork's patch line, a new
Agent release in the SDK index, and a push of the fork, which only a
maintainer makes. nano-ros's own publishers can no longer send such a sample,
and no nano-ros subscriber takes a cut one.

**The fork patch, built and measured (2026-12-02).** Committed locally on
both patch lines (`nano-ros-2.4.3` 3be0681, `nano-ros-2.4.2` abfac3d, the
same one-hunk change to `Processor.cpp`), and the 2.4.2 line built against
Humble's Fast-DDS as `scripts/xrce-agent/build.sh` builds it. A stock rclpy
publisher (`rmw_cyclonedds_cpp`, RELIABLE) sent one small sample, one of the
size below, then three small ones, relayed by the Agent to an XRCE
subscriber. The size is the serialized sample, CDR header included:

| sample | 6d25eb5 (the current drop) | abfac3d (counts the subheader) |
| --- | --- | --- |
| 65,528 | | delivered whole, and the 3 after it |
| 65,529 / 65,530 | | dropped with the log line; the 3 after it arrive |
| 65,531 / 65,532 | **Agent wedged** at 87 % of a core; nothing after the first sample | dropped with the log line; the 3 after it arrive |
| 65,533 / 65,535 / 65,536 / 70,000 | dropped; the 3 after it arrive | dropped; the 3 after it arrive |

The relayed limit is 3 bytes below nano-ros's own (65,531): the Agent's
DATA payload carries the sample's length word and is padded to 4 bytes, so a
relayed sample of 65,529 to 65,532 bytes is a 65,532-byte payload, 65,536
with its subheader. Its log line names that size (`its DATA submessage is
65536 bytes with its subheader`). What remains is the fork push and an Agent
release in the SDK index.

## Reproduce

The bench as first measured used a 1 MiB subscriber entry and a 2 MiB stream
window. No sample can fill more than 65,531 bytes of either, so the build now
refuses an entry above that (see "The boundary, end to end" above), and the
bench is sized to the wire's own maximum: 17 fragments of 4,096 bytes hold the
largest sample, and 32 leaves the reliable stream its retransmit headroom.

```
cd packages/testing/nros-bench/stress-xrce
nros dev codegen rust
NROS_XRCE_TRANSPORT_MTU=4096 NROS_XRCE_CUSTOM_TRANSPORT_MTU=4096 \
NROS_XRCE_STREAM_HISTORY=32 NROS_XRCE_SUBSCRIBER_BUFFER_BYTES=65531 \
NROS_XRCE_SUBSCRIBER_RING_DEPTH=2 NROS_PARAMS_SERVICE_INBOX_BYTES=8192 \
  cargo build --release
MicroXRCEAgent udp4 -p 2019 &
MODE=listener PAYLOAD_SIZE=70000 EXPECTED_COUNT=5 ./target/release/xrce-stress-test &
MODE=talker PAYLOAD_SIZE=70000 PUBLISH_COUNT=5 ./target/release/xrce-stress-test
# before the fix -- listener: Received: seq=0 size=4464 valid=false (x5)
# now -- every publish fails with MessageTooLarge; the listener takes nothing
```

## Folded in: issue 3079, a stall at the 65,531-byte limit (2026-12-07)

Issue 3079 is the same bench and size band, and was folded here when the
issues were reconciled before the move to GitHub. Its text follows; the
file is archived as a duplicate.

### What happens

On the phase-574 `stress-xrce` bench, a talker publishes five samples of
65,531 serialized bytes (the most XRCE carries) 200 ms apart. In some runs
the first publishes return `Ok`, the listener never receives any of them,
and the talker's reliable output window never drains: every later publish
in that run is refused (`MessageTooLarge` before issue 3078's fix,
`WouldBlock` after it, both correct for a full window). The listener reports
nothing for 30 s. No error reaches the listener, and the talker was told
`Ok`, so the loss is silent.

### Measured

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

### Where to look

- Whether the Agent ever acknowledged the stalled fragments: the talker's
  window staying full means no ACKNACK advanced `last_acknown`. The Agent at
  `-v6` (or a pcap of the UDP port) during a stalled run would say whether
  the fragments reached it.
- The client's fragmented write at the window edge
  (`uxr_prepare_reliable_buffer_to_write`, the `buffer_size + SUBHEADER_SIZE
  >= buffer_capacity` branch), at exactly the largest sample.
- The Agent's reassembly of a 65,535-byte submessage (subheader included),
  the largest its 16-bit count can hold.

### Reproduce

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
