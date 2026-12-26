---
rfc: 0028
title: "E2E Safety Protocol Integration Analysis"
status: Stable
area: rmw-wire
since: 2026-02
last-reviewed: 2026-12-03
implements-tracked-by: [phase-35, phase-597, phase-598]
supersedes: []
superseded-by: null
---

# E2E Safety Protocol Integration Analysis

> Date: 2026-02-14
> Prerequisite: `docs/research/safety-critical-platform-study.md`
> Status: Implemented by phase-35 (`docs/roadmap/archived/phase-35-safety-hardening.md`, Complete), on zenoh only. §7 records what was built (amended 2026-11-13; companion frames from stock ROS 2 publishers added 2026-12-20).

## 1. Problem Statement

nano-ros treats zenoh as a trusted transport. Messages are serialized (CDR), transmitted over zenoh, and deserialized without any integrity verification. In safety-critical deployments (Autoware safety island), the transport channel must be treated as **untrusted** — the EN 50159 "black channel" principle.

Currently missing:
- No CRC or checksum on message payloads (corruption undetected)
- No subscriber-side sequence tracking (message loss undetected)
- No duplicate detection (message repetition undetected)
- No freshness validation (stale messages accepted silently)
- No source authentication (masquerade undetected)

## 2. Existing Infrastructure

The nano-ros transport layer already carries metadata that partially addresses these concerns, but only on the publisher side — the subscriber does not validate any of it.

### RMW Attachment (33 bytes, already implemented)

Every published message includes a zenoh attachment with:

| Offset | Size | Field                       | Purpose                                |
|--------|------|-----------------------------|----------------------------------------|
| 0-7    | 8    | `sequence_number` (i64 LE)  | Monotonically increasing per publisher |
| 8-15   | 8    | `timestamp` (i64 LE, nanos) | Publication time                       |
| 16     | 1    | VLE length (always 16)      | GID size prefix                        |
| 17-32  | 16   | `rmw_gid`                   | Random per-publisher identifier        |

This exists for rmw_zenoh_cpp interoperability. The subscriber parses it into `MessageInfo` but **does not validate** sequence continuity, freshness, or source identity.

### Message Data Flow

```
Publisher side:
  User msg → CdrWriter::serialize() → CDR payload (with 4-byte header)
  CDR payload → ShimPublisher::publish_raw()
    → Compute seq++, timestamp
    → Serialize 33-byte RMW attachment
    → zenoh publish(payload, attachment)

Subscriber side:
  zenoh callback → Copy payload + attachment to static SubscriberBuffer
  User calls take_serialized() → Copy from static buffer to user buffer
  User buffer → CdrReader::deserialize() → User msg
  (Attachment parsed into MessageInfo but NOT validated)
```

### Key Observations

1. **Sequence numbers exist** but are never checked by subscribers. Gap detection is trivial to add.
2. **Timestamps exist** but are never validated. Freshness checking requires a clock source.
3. **Publisher GID exists** but is never verified. Source authentication requires a registration mechanism.
4. **CRC is completely absent**. Must be added to detect payload corruption.
5. The attachment travels out-of-band from the CDR payload in zenoh. This is actually beneficial — the CRC in the attachment provides a diverse check (different data paths).

## 3. EN 50159 Threat Model Applied to nano-ros

EN 50159 defines 7 threat classes for communication over untrusted channels:

| Threat           | EN 50159 Defense  | nano-ros Current State        | Integration Approach                                           |
|------------------|-------------------|-------------------------------|----------------------------------------------------------------|
| **Corruption**   | CRC               | None                          | Add CRC-32 covering CDR payload, stored in extended attachment |
| **Repetition**   | Sequence number   | Seq exists, not checked       | Subscriber tracks expected sequence, flags duplicates          |
| **Deletion**     | Seq + timeout     | Seq exists, not checked       | Subscriber detects sequence gaps                               |
| **Insertion**    | Seq + auth        | Seq exists, not checked       | Sequence validation rejects unexpected messages                |
| **Resequencing** | Sequence number   | Seq exists, not checked       | Subscriber validates monotonic sequence                        |
| **Delay**        | Timestamp/timeout | Timestamp exists, not checked | Subscriber compares message timestamp to current time          |
| **Masquerade**   | Authentication    | GID exists, not checked       | Subscriber validates expected source GID                       |

**Key insight**: 5 of 7 defenses only require subscriber-side validation of data that already exists in the attachment. Only CRC requires new publisher-side computation.

## 4. Where CRC Fits in the Architecture

### Option A: Extend the zenoh attachment (recommended)

Append 4 bytes of CRC-32 after the existing 33-byte RMW attachment:

```
Existing attachment (33 bytes):
  [seq:8][timestamp:8][vle:1][gid:16]

Extended attachment (37 bytes):
  [seq:8][timestamp:8][vle:1][gid:16][crc32:4]
```

The CRC covers the CDR payload bytes (not the attachment itself).

**Interoperability**:
- rmw_zenoh_cpp reads exactly 33 bytes using VLE parsing → extra bytes ignored
- nano-ros without safety feature reads 33 bytes → `RmwAttachment::deserialize()` checks `buf.len() < RMW_ATTACHMENT_SIZE` and succeeds
- nano-ros with safety feature reads 37 bytes → extracts CRC from bytes 33-36

**Trade-offs**:
- (+) CDR payload format unchanged — standard ROS 2 messages
- (+) CRC travels a different data path than payload (diverse integrity)
- (+) Backwards-compatible with existing publishers/subscribers
- (-) Requires increasing `SubscriberBuffer.attachment` from 33 to 37 bytes (trivial: +32 bytes across 8 buffers)

### Option B: CRC as footer after CDR payload

Append CRC after the CDR data in the payload itself.

**Trade-offs**:
- (+) Self-contained, CRC travels with the data it covers
- (-) Breaks ROS 2 interop: rmw_zenoh subscribers see extra bytes after CDR data
- (-) CDR deserializer may fail or produce garbage from the CRC bytes
- (-) Not backwards-compatible

### Option C: Separate safety topic

Publish safety metadata on a parallel topic (e.g., `/chatter/_e2e`).

**Trade-offs**:
- (+) No modification to existing messages at all
- (-) Timing correlation between data and safety metadata is complex
- (-) Doubles zenoh topic count
- (-) Additional bandwidth and latency

**Recommendation**: Option A. The zenoh attachment is the natural out-of-band channel for metadata, already used for sequence/timestamp/GID. Adding CRC there is consistent with the existing pattern.

## 5. CRC Algorithm Selection

| Algorithm            | Table Size | Speed                  | Detection                                                               | Standard Usage                      |
|----------------------|------------|------------------------|-------------------------------------------------------------------------|-------------------------------------|
| CRC-8                | 256 bytes  | Fast                   | Weak (8-bit, misses multi-bit errors)                                   | I2C, 1-Wire                         |
| CRC-16/CCITT         | 512 bytes  | Fast                   | Good for short messages (<4KB)                                          | HDLC, X.25                          |
| **CRC-32/ISO-HDLC**  | 1024 bytes | Fast                   | Excellent (detects all 1-3 bit errors, most burst errors up to 32 bits) | **Ethernet, AUTOSAR E2E, EN 50159** |
| CRC-32C (Castagnoli) | 1024 bytes | Fast (hw accel on x86) | Excellent (better burst detection than ISO)                             | iSCSI, ext4                         |

**Recommendation**: CRC-32/ISO-HDLC (polynomial 0xEDB88320 reflected). Standard Ethernet CRC, used by both AUTOSAR E2E Profile 1/2 and EN 50159. 1KB lookup table is acceptable for embedded (nano-ros already uses 8KB for subscriber buffers). Deterministic execution time for WCET analysis.

The lookup table can be `const`-generated at compile time, requiring no runtime initialization.

## 6. Subscriber-Side Validation Logic

### Sequence Tracking

```
State: expected_seq (i64), initialized to -1 (no message received)

On receive(message_seq):
  if expected_seq == -1:
    // First message — no gap detection possible
    expected_seq = message_seq + 1
    return IntegrityStatus { gap: 0, duplicate: false }

  if message_seq == expected_seq:
    // Normal: contiguous delivery
    expected_seq = message_seq + 1
    return IntegrityStatus { gap: 0, duplicate: false }

  if message_seq < expected_seq:
    // Duplicate or resequenced (out-of-order)
    return IntegrityStatus { gap: 0, duplicate: true }

  if message_seq > expected_seq:
    // Gap: (message_seq - expected_seq) messages lost
    gap = message_seq - expected_seq
    expected_seq = message_seq + 1
    return IntegrityStatus { gap: gap, duplicate: false }
```

### CRC Validation

```
On receive(payload, attachment, attachment_len):
  if attachment_len <= 33:
    // No CRC in attachment (legacy or ROS 2 publisher)
    return IntegrityStatus { crc_valid: None }

  expected_crc = u32_from_le(attachment[33..37])
  actual_crc = crc32(payload)

  if actual_crc == expected_crc:
    return IntegrityStatus { crc_valid: Some(true) }
  else:
    return IntegrityStatus { crc_valid: Some(false) }
```

### Freshness Validation

Requires a monotonic clock source, which is platform-dependent:
- POSIX: `clock_gettime(CLOCK_MONOTONIC)`
- Zephyr: `k_uptime_get()`
- Bare-metal: DWT cycle counter (already in nano-ros BSPs)
- RTIC: monotonic timer

This is the most complex part because `no_std` has no standard clock API. A trait-based clock abstraction would be needed:

```
trait MonotonicClock {
    fn now_ms(&self) -> u64;
}
```

**Recommendation**: Defer freshness validation to a follow-up. CRC + sequence tracking provides strong integrity without a clock dependency.

## 7. As built

This section replaces the 2026-02 integration plan, which said the zenoh
backend needed no change and that every backend would carry the protocol
through `nros-rmw`. Neither held. Amended 2026-11-13 (issue 2487).

### E2E integrity is zenoh-only

- **The carrier is the zenoh attachment** (§4 option A). The CRC is computed
  and checked in the zenoh backend's own `safety-e2e` feature
  (`nros-rmw-zenoh`'s shim), not in `nros-rmw`. `nros-rmw/safety-e2e` holds
  only the shared types: `crc32`, `IntegrityStatus` and `SafetyValidator`.
- **A backend states that it carries the protocol** in its `nros-rmw.toml`:
  `[rmw.capabilities] safety = "<its feature>"`. Only zenoh declares it.
  Cyclone DDS, XRCE-DDS and uORB declare nothing and have no CRC carrier:
  §4 option B, a payload footer, was rejected for interop, and no DDS inline-QoS
  carrier exists.
- **A `safety` declaration on a backend that does not carry it is refused at
  build time**, on every road that lowers the capability: the cargo road's
  facade and leaf selection, the Zephyr west Rust road
  (`backend_link::undeclared_capability_refusal`), the cmake road
  (`nros_feature_set`), and the Zephyr C/C++ road (`zephyr/CMakeLists.txt`).
  The refusal names the backend and the backends that do carry the capability.
  It used to warn and build on, which left the validated-subscription API in
  the image with no check behind it. The same rule covers every capability
  with a backend half, `link-tls` included.

### What a subscriber is told

- The `nros-rmw` trait default `take_validated`, and the cffi seam that
  Cyclone, XRCE and uORB sit behind, return `crc_valid: None`, `gap: 0` and
  `duplicate: false`. That means "not checked". It does not mean valid.
- **`IntegrityStatus::is_valid()` is true only for a checked, matching CRC**:
  `gap == 0 && !duplicate && crc_valid == Some(true)`. A sample with no CRC is
  never valid, whatever the reason the CRC is missing. Before 2026-11-13 it
  accepted `None`, which made the check fail open on a backend with no
  carrier. The Verus model (`nros-verification/src/safety.rs`,
  `integrity_is_valid`) states the same rule, and proves it (proof 5,
  `is_valid_correctness`, including `!crc_known ==> !is_valid`; run on
  2026-11-13 after issue 2499 repaired the Verus lane).
- The C and C++ surfaces pass the raw verdict: `crc_valid` is `1` (match),
  `0` (mismatch) or `-1` (no CRC). The in-tree C and C++ safety listeners
  already count only `1` as valid.
- An application that wants to accept samples from publishers built without
  safety reads `crc_valid` itself and decides. `is_valid()` does not make
  that choice for it.

### Per-frame freshness

Amended 2026-12-03 (phase-597). Amended 2026-12-17 (nano-ros #6880): the
contract's `max_age` was retired by ros-launch-manifest v0.3.48 and split into
`max_latency` (one hop, publish to take; a later sample counts as lost) and
`max_outage` (a silence bound). The per-frame bound below judges the frame's
own delay, so it is `max_latency`: the verdict `stale` became `late`, and every
`max_age` spelling of the API became `max_latency`. The silence half is the
executor's outage watchdog (`silence-runtime`), not this verdict.

- **The age is a fact on every validated sample.** `IntegrityStatus::age_ms`
  is the receiver's wall clock minus the source timestamp in the attachment
  (bytes 8..16, ns since the Unix epoch), in ms. A stamp from the future,
  which clock skew produces, is age 0.
- **It assumes synced clocks.** The publisher stamps its wall clock and the
  receiver ages it against its own, so the age is only as accurate as the
  sync between the two hosts. Nothing in the protocol measures or corrects
  that skew.
- **An age that cannot be judged is `None`.** That covers a receiver with no
  wall clock, and a publisher with none. A publisher with no wall clock stamps
  a counter (1 ms a message, from 0), so a stamp before
  `FRESHNESS_STAMP_FLOOR_NS` (2020-01-01T00:00:00Z) is read as "no wall
  clock". No wire field says so.
- **The verdict is per frame, and only against a stated bound.** A frame
  that took longer than the bound, or of unknown age, is `late`, and
  `is_valid()` requires `!late`. With no bound, nothing is late and
  `is_valid()` means what it did before. One rule decides it,
  `IntegrityStatus::judged_against`. An unknown age stays fail-closed here
  even though the contract monitor counts such a take as on time: this
  verdict vouches for one frame, and a bound the subscription stated cannot
  be shown met.
- **Where the bound comes from.** A subscription states it
  (`.safety().max_latency(ms)` on the typed builder). One that states none
  takes its topic's contract `max_latency` (the sub monitor row, where the
  link's clocks are comparable), so a contracted endpoint refuses per frame
  what its monitor reports per check. The
  executor holds the bound and judges the age the backend reports, on every
  validated callback path (Rust typed, Rust raw, C/C++ callback). A
  `SafetyValidator` used directly takes it with `set_max_latency`. C and C++
  state it in the subscription options (`rcl_subscription_options_t::max_latency_ms`,
  `rclcpp::SubscriptionOptions::max_latency_ms`; `0` = none of its own), a
  field appended so every earlier field keeps its offset. The polling takes
  have no executor and so no contract row; they report `age_ms` and leave
  the comparison to the caller.
- **Arrival timeouts are not this.** "Nothing arrived for N ms" is the
  contract's `max_outage`, judged by the executor's outage watchdog with no
  frame at all, or the deadline QoS event. A per-frame verdict judges a frame
  that did arrive.
- C and C++ carry the same two facts: `age_ms` (`-1` when unknown) and
  `late`.

### Rulings (2026-12-03)

Ruled on the gaps a safety consumer reported (GitHub #5310):

- **(a)** Freshness is a per-frame age verdict only, with the synced-clock
  assumption stated. Arrival timeouts stay with the deadline event.
- **(b)** Counter-fallback stamps are detected by a fixed time floor, with
  no wire change.
- **(c)** The Data ID is an implicit CRC seed: no wire field. A frame from a
  source with a different Data ID fails its CRC, as in AUTOSAR P01/P02.
- **(d)** A mismatch in what the CRC covers (its input version) is refused.
  A receiver does not accept the old input during a migration.
- Registering an expected publisher GID is not adopted: the GID is random
  per boot, so it cannot be configured ahead of time, and the Data ID covers
  masquerade.

(c) and (d) land with the CRC-input revision, "Data ID and header coverage"
below (phase-598).

### Data ID and header coverage (2026-12-03)

> **Status:** the wire revision (W1) is implemented (`nros_rmw::frame_crc`, the
> zenoh shim's `seal_safety_tail` and `safety_tail_verdict`; GitHub #6037), and
> so is stating the Data ID (W2, GitHub #6038): `TopicInfo::data_id`, the
> builders and options below, and the zenoh publisher and subscriber seeding
> and checking each CRC with their own endpoint's ID. The contract's Data ID
> (W3) follows.

Implements rulings (c) and (d). It changes what the CRC covers, so it is one wire
revision, the CRC input's version 2. Version 1 is the input before it: the CRC over
the payload alone, with no version on the wire.

**On the wire.** The safety tail after the 33-byte RMW header grows by one byte:

```
version 1 (today):  [header:33][crc32:4]               37 bytes
version 2:          [header:33][crc32:4][version:1=2]  38 bytes
```

The CRC offset does not move. The version byte sits after the CRC so a reader of
either version finds the CRC where it always was.

**What the CRC covers.**

```
crc32( data_id:2 (LE) ‖ header:33 ‖ version:1 ‖ payload )
```

- **The Data ID is an implicit seed** (ruling c), as in AUTOSAR P01/P02. It is
  part of the CRC input and never sent. A frame from a source whose Data ID
  differs fails its CRC, which detects masquerade and insertion across
  endpoints. A mismatch reads `crc_valid = Some(false)`, the same as
  corruption: the receiver cannot tell the two apart, and AUTOSAR does not
  try to.
- **The header is covered**: the sequence number, the source timestamp and
  the publisher GID. Today a corrupt header goes undetected, and a corrupt
  sequence number can push the tracker ahead so that later good frames read
  as duplicates.
- **The version byte is covered**, so a flipped version cannot steer a
  receiver to a different input.

**The Data ID.** It is 16 bits and stated per endpoint, on both ends. A
consumer with an 8-bit interface uses a 16-bit ID with a zero high byte. A
publisher and a subscription meant for each other state the same ID.
Unstated, it is `0`. How it is stated:

- Rust: the typed builders, `.safety().data_id(id)` on a subscription and the
  same on a publisher.
- C: `rcl_subscription_options_t` and `rcl_publisher_options_t` each have two
  reserved bytes at an aligned offset, so `data_id` (`uint16_t`) takes them
  and neither struct changes size.
- C++: `nros_cpp_subscription_options_t` takes `data_id` after `max_latency_ms`.
  On a 64-bit target it fits the tail padding, so the size does not change.
  `nros_cpp_publisher_create` has no options struct, so it gains one,
  `nros_cpp_publisher_options_t`, through a sibling
  `nros_cpp_publisher_create_with_options` on the precedent of
  `nros_cpp_subscription_create_with_options` (a NULLable pointer, NULL meaning
  all defaults); `rclcpp::PublisherOptions::data_id` reaches it.
- The contract: an endpoint row may state `data_id`. It is the default for an
  endpoint that states none, as the contract `max_latency` is for freshness.
- The backend gets it in `TopicInfo::data_id`. The cffi seam does not carry it
  yet: no backend behind the seam has a CRC carrier (piece 3).

**What a receiver of version 2 does.**

| Frame                                            | `crc_valid`   | Tracker      |
|--------------------------------------------------|---------------|--------------|
| No header (under 33 bytes)                       | `None`        | as today     |
| Header, no tail (33 to 36 bytes; not safety)     | `None`        | advanced     |
| Version 1 tail (37 bytes)                        | `None`        | advanced     |
| Version 2 tail, CRC matches                      | `Some(true)`  | advanced     |
| Version 2 tail, CRC fails (corrupt or Data ID)   | `Some(false)` | not advanced |
| Tail with an unknown version                     | `None`        | advanced     |

- **A version mismatch is refused** (ruling d). A receiver of version 2 does
  not check a version 1 CRC, even during a migration, and reports it as not
  checked (`crc_valid = None`, so `is_valid()` is false). A frame of a later
  version is refused the same way.
- **A frame whose CRC fails does not advance the tracker.** With the header
  covered, a failing CRC means the sequence number and the GID cannot be
  trusted either. The frame reports no gap and no duplicate, its age is
  unknown (so it is `late` under a bound), and the next good frame is judged
  against the last good one.

**What an older receiver does with a version 2 frame.** The zenoh-pico
subscriber ring copies an attachment into a fixed slot (37 bytes with safety,
33 without), and one longer than its slot reads as no attachment at all
(`zpico_ring_push`, `zpico.c`). So a safety receiver built before this
revision sees a 38-byte frame as carrying no header: `crc_valid = None`, no
sequence tracking, age unknown. The frame is refused as unchecked, which is
what ruling (d) asks for. A version 2 receiver's slot grows to 38 bytes.

The same rule already applies today, and §8 says otherwise: a nano-ros
receiver built without safety has a 33-byte slot, so a 37-byte safety frame
reaches it with no attachment, not with "extra attachment bytes ignored". It
loses the sequence number and the source timestamp (its message info and the
age monitor see none). This amendment corrects §8. Whether the ring should
keep the first slot's worth of a longer attachment instead of dropping it was
ruling (h) below. ROS 2's `rmw_zenoh` parses the attachment itself, and W1's
acceptance checks it still receives a version 2 frame.

**Rulings on the review (2026-12-03).** Recorded on GitHub #5358.

- **(e)** A version 1 frame reads `crc_valid = None`, the same as a frame from
  a publisher built without safety. There is no distinct verdict: either way
  the frame is refused, and the operator's fix is the same.
- **(f)** An unstated Data ID is `0`, and two ends that both leave it unset
  match. The book says this gives no masquerade protection between them. A
  safety endpoint that states none is not refused.
- **(g)** A failing CRC does not advance the tracker. This changes what a
  corrupt frame reports: today it can report a gap or a duplicate.
- **(h)** The ring keeps the first slot's worth of a longer attachment in a
  receiver without safety, so it reads a safety frame's header. A safety
  receiver keeps the drop, so a tail of a version it does not know reads as
  unchecked rather than as a CRC that never matches. This is its own fix,
  outside this revision (issue 3097).

**Work split** (phase doc): W1 is the wire revision with the Data ID fixed at
`0`. W2 lets a subscription and a publisher state a Data ID. W3 makes the
contract's Data ID the default. W4 is docs and a two-process check. W1 alone
changes the wire, so the wire changes once.

### Companion frames from stock ROS 2 publishers (2026-12-20)

GitHub #7325, requested by the L4 port. A stock ROS 2 node (rclcpp on
`rmw_cyclonedds_cpp` or `rmw_zenoh_cpp`) carries no nano-ros E2E header, and
the island it talks to may run no router and no gateway node. play_launch
ships a library preloaded into such a node that publishes, for every message
of a protected topic `T`, a **companion frame** on `/si/e2e` + `T`. nano-ros
verifies those frames in its transport. The wire format is fixed by that
library and tested on both sides against one vector file (play_launch
`src/play_launch_e2e/tests/vectors/e2e_companion.json`, copied unchanged into
`nros-rmw/tests/vectors/`).

**The frame.** The companion topic carries `std_msgs/msg/UInt8MultiArray`
with an empty layout and T's QoS; its `data` is a 19-byte big-endian header
and T's CDR payload as `rmw_serialize` emits it:

| Offset | Field       | Type | Meaning                                                   |
|-------:|-------------|------|-----------------------------------------------------------|
| 0      | `data_id`   | u16  | the interface's Data ID                                    |
| 2      | `counter`   | u8   | per companion publisher; from 0, +1 a frame, wraps 255→0   |
| 3      | `length`    | u32  | payload bytes                                              |
| 7      | `timestamp` | u64  | `CLOCK_REALTIME` at publish, ns since the Unix epoch       |
| 15     | `crc`       | u32  | CRC-32/ISO-HDLC over bytes 0..15, then the payload         |
| 19     | payload     |      | T's CDR, encapsulation header first                        |

Two differences from nano-ros's own frames, both fixed by the sender:

- **The Data ID is a wire field**, covered by the CRC, not an implicit seed
  (ruling (c) above). An intact frame for another interface is therefore told
  apart from a corrupted one: `wrong_data_id` and `crc_mismatch` are separate
  verdicts.
- **The counter is 8 bits.** A counter one past the expected one is in order;
  up to 127 past it, the frames between were lost. Further on (128 to 255
  past), the counter cannot tell an old frame (repeated or reordered) from the
  first frame after an outage of 128 or more, and the frame's timestamp breaks
  the tie: stamped strictly later than every frame taken so far, and not further
  ahead of the receiver's clock than the future-stamp tolerance, it is a
  re-sync, taken with `gap` set to the fewest frames that can have been lost,
  and the expectation follows it; otherwise it is old and does not move the
  expectation. The stamp a re-sync must beat is a high-water mark of the
  frames taken that were not stamped too far ahead (a late frame counts, so a
  sender whose every frame is late still sets it): a refused, duplicate or
  far-future frame cannot pin it, and since it is never lowered,
  a sender's clock stepping back cannot let a replay of an earlier frame
  re-sync. The timestamp decides only that tie: a frame 0 to 127 past is
  taken whatever its stamp, and no frame the counter reads as in order or
  lost is refused for its stamp. A sender whose clock steps back during the
  outage, or that stamps 0, reads as old until its counter is back within 127
  of the expected one (up to 128 frames). A frame from
  another publisher GID starts the sequence again with `publisher_changed` and
  no loss counted. A frame that is refused (below) does not move it either.
- **The publisher GID is not authenticated.** A frame from another publisher
  GID also starts the timestamp mark again from its own stamp, so a sender
  restarted with its clock stepped back is not held behind its predecessor's
  stamps. The publisher GID comes from the transport and is not covered by
  the frame's CRC. The check therefore guards against faults (corruption,
  loss, repetition, delay, a frame meant for another interface), not against
  a source that can present a GID of its choosing: a frame under a new GID is
  taken as a new publisher and re-baselines the counter and the timestamp
  mark, bounded only by the freshness floor. Source authentication is not
  provided (§7 rulings: expected-GID registration not adopted). Recorded as
  GitHub #7615. A backend that reports no GID cannot tell a restart at all;
  a restarted sender with a stepped-back clock then recovers through the
  counter window.

The CRC, the freshness floor, `frame_age_ms` and `judged_against` are the
same functions nano-ros's own frames use (`nros_rmw::safety`), so an age that
cannot be judged is `late` under a bound here too.

**The verdicts**, in the order they are checked: `short_header` (under 19
bytes, or a received message that is not an empty-layout `UInt8MultiArray`),
`length_mismatch` (cut or padded), `crc_mismatch`, `wrong_data_id`; then, for
a frame with a message, `repeated`, `lost:n` and `late` in its
`IntegrityStatus` (`duplicate`, `gap`, `late`), with `publisher_changed` and
`crc_valid = Some(true)`.

**Where it runs.** `nros_rmw::companion` is the verifier: pure, no I/O, no
allocation. A subscription on a topic declared as received through companion
frames (see below) is opened by `open_subscription` on the companion topic,
typed as `UInt8MultiArray`, with `TopicInfo::companion_data_id` set and its
receive hint and slot grown by the wrapper and the header (35 bytes). The
backend's take paths unwrap each frame, verify it and hand back T's CDR in the
caller's buffer, so the executor deserialises T and calls the application's
callback on T: application code does not change. A validated (`.safety()`)
subscription gets the verdict in its `IntegrityStatus`; a plain one gets the
message. On zenoh this is in `ZenohSubscriber`; a companion subscription has
no in-place dispatch. A backend that does not verify frames itself gets the
same verifier one layer up (see "Companion frames on a backend that does not
verify them" below).

**No silent drop.** A frame with no message to deliver (the four refusals) is
counted per subscription, logged (the first, then every 64th) and passed to
the process's fault hook (`nros_rmw::companion::set_fault_hook`), with the
original topic and the reason. The hook runs **inside the subscription's own
take**, on the executor's dispatch of that subscription, before the take moves
on to the next frame. So a refusal is reported in arrival order: after the
messages delivered before it and before those after it, on the same thread.
The L4 port raises its E2E fault event from the hook.

**C and C++** (GitHub #7352). The same table and fault hook, set from C
with `rclc_e2e_companion_set_table()` (rows of a fully resolved topic and a
Data ID, over the caller's own static array, which nros-node asks through a
lookup instead of copying) and `rclc_e2e_companion_set_fault_callback()` (a
function and a context, told the reason and its detail: the declared and
received lengths, or the carried and expected Data IDs). C++ wraps both as
`nros_e2e::companion::set_table()` / `set_fault_callback()` in
`<nros/e2e_companion.hpp>` (nano-ros-only C++ API has its own namespace). A C or C++
callback subscription goes through the executor's `open_subscription`, so
it is routed like a Rust one.

**Polling subscriptions are refused** on a companion topic, in Rust, C and
C++: a polling handle copies into a buffer sized for the message, with no
room for the frame, and its creation does not go through
`open_subscription`, so it would otherwise open the original topic and wait
for samples the stock publisher sends only as frames. Without `safety-e2e`
every subscription on a companion topic is refused, for the same reason.

**Where the carrier and Data ID are declared** (user ruling, 2026-12-20,
rlm v0.3.63). The contract states the topic's Data ID once
(`topics.<t>.e2e: { data_id }`), and a subscriber may require protection
(`e2e: required`). Each target's platform file states how it carries it
(`realization.topics.<t>.e2e: { carrier: companion | native }`), so one
contract serves a Linux host (companion only) and two nano-ros images
(native). play_launch builds its library's table from the same contract.

nano-ros lowers it in `nros_orchestration_ir::e2e_companion`, sliced to the
nodes the image keeps: a protected topic one of them subscribes to or
publishes is a row of a companion table when its carrier is `companion`, which
`nros::main!` bakes and installs before any subscription or publisher exists,
with a compile-time assertion that the build has `safety-e2e`. It refuses at build time: carrier `native`
(the contract's Data ID is not carried in nano-ros's own header yet), no
carrier, an `e2e: required` subscriber on an unprotected topic, and a
companion topic on a road with no companion table yet (`nros dev codegen entry`
for C/C++, `codegen-system`). At run time a subscription on a companion topic
is refused without `safety-e2e`, and on a polling handle, whose buffer has no
room for the frame. `set_companion_table` stays the path for a hand-written
Rust entry.

**Sending companion frames** (2026-12-21). A nano-ros publisher on a topic the
table names sends every sample twice: on the topic unchanged, so stock
subscribers keep receiving it, and as a frame on the companion topic, a
`std_msgs/msg/UInt8MultiArray` with the topic's QoS. The frame is the one the
receiver checks, byte for byte: `nros_rmw::companion::CompanionSender` writes
it (one counter per publisher, from 0, advanced only for a frame handed to the
transport; `timestamp_ns` from the wall clock, `0` on a port without one).
The executor marks the publisher (`TopicInfo::companion_data_id`, carried
across the C ABI in `rmw_publisher_options_t.e2e_companion`) at the one
prologue every executor publisher passes, so C and C++ publishers send frames
too. Sending is the backend's job, as receiving is: zenoh creates the
companion publisher beside the original, with its own graph identity, and
sends the frame right after the sample; the frame is staged on the heap, so
the backend needs `alloc` as well as `safety-e2e` (the FreeRTOS board enables
it). A backend that does not send frames refuses the publisher rather than
publish the topic alone, and so does a build without `safety-e2e` (or, on
zenoh, without `alloc`) and an on-demand publisher.

**Not done yet.** The companion type's hash under Jazzy (the key expression
names it; Humble's is `TypeHashNotSupported`); carrier `native`
with the contract's Data ID; sending companion frames from a backend other
than zenoh; receive sizing from T's stated bound in the sizing descriptor.

### Companion frames on a backend that does not verify them (2026-12-26)

Receiving companion frames needs no CRC carrier on the wire: a frame is an
ordinary `UInt8MultiArray` sample on the companion topic. So the verifier runs
in the C-backend layer (`nros-rmw-cffi`) for a backend that does not verify
frames itself. Such a backend refuses a subscription created with the
companion option (`NROS_RMW_RET_UNSUPPORTED`, as `rmw_entity.h` obliges it
to). The layer then re-creates the subscription as an ordinary one of the
companion topic and runs `CompanionReceiver` on every take path, with the
in-place and borrow paths turned off for it. A backend that verifies natively
(zenoh) is untouched. Cyclone DDS carries the companion message type as its
own descriptor, beside the graph type, so an image that never names
`std_msgs` still resolves it. That descriptor's symbol is renamed so that it
cannot collide with an image's own `std_msgs`.

That made a second capability necessary, because `safety` means "this
image's backend carries the CRC", and issue 2487 refuses it on a backend that
does not:

| Capability | Lowers to | Backend half | Refused when |
| --- | --- | --- | --- |
| `safety` | the umbrella's `safety-e2e`, and the backend's own feature named in `[rmw.capabilities] safety` | the CRC attach and check on every endpoint; for zenoh, also companion frames | the image's backend declares no `safety` (issue 2487) |
| `e2e-companion` | the umbrella's `safety-e2e` only | none: the C-backend layer verifies companion frames for any backend | never on its own. It does not stand in for `safety`: an image that declares both on a backend with no CRC carrier is still refused |

`e2e-companion` claims nothing about the image's native endpoints. A
validated subscription of a topic that is not a companion topic still reports
`crc_valid = None` on such a backend, because nothing checked it. The image
asked only for its companion frames to be checked, and they are. Both roads
lower it from one registry row (`capability_resolver::CAPABILITIES`): the
cargo road through the entry's `nros` features, and the cmake and Zephyr roads
through `nros_capability_features` and `_nros_cap_suffix`. It has no cmake
knob, so it never sets `NROS_SAFETY_E2E`, which those roads turn back into
`safety`.

### Feature wiring

`nros/safety-e2e` enables `nros-node/safety-e2e`, `nros-rmw/safety-e2e` and
`nros-rmw-cffi?/safety-e2e`. It names no backend, because cargo features do
not propagate upward. The backend's own feature is reached through the
capability lowering (`capability_resolver::CAPABILITIES`, row `safety`) and
the board crate's forward of it.

### Memory impact (design estimate, 2026-02, not re-measured)

| Component                           | Without `safety-e2e` | With `safety-e2e`        |
|-------------------------------------|----------------------|--------------------------|
| CRC-32 lookup table                 | 0                    | +1024 bytes (.rodata)    |
| Subscriber attachment buffers (8x)  | 8 × 33 = 264 bytes   | 8 × 37 = 296 bytes (+32) |
| SafetyValidator per subscriber (8x) | 0                    | 8 × ~24 = 192 bytes      |
| **Total**                           | —                    | **+1248 bytes**          |

Negligible for any embedded target (even Cortex-M0 has 16+ KB SRAM).

## 8. ROS 2 Interoperability Matrix

| Sender               | Receiver             | CRC                              | Sequence    | Result               |
|----------------------|----------------------|----------------------------------|-------------|----------------------|
| nano-ros (safety)    | nano-ros (safety)    | Validated                        | Tracked     | Full E2E protection  |
| nano-ros (safety)    | nano-ros (no safety) | Attachment dropped (see below)   | Not tracked | Delivered, no sequence or source timestamp |
| nano-ros (safety)    | ROS 2 (rmw_zenoh)    | Ignored (extra attachment bytes) | Not tracked | Works, no protection |
| nano-ros (no safety) | nano-ros (safety)    | `crc_valid: None`                | Tracked     | Delivered, `is_valid()` false |
| ROS 2 (rmw_zenoh)    | nano-ros (safety)    | `crc_valid: None`                | Tracked     | Delivered, `is_valid()` false |

Corrected 2026-12-03: a receiver without safety does not ignore the CRC
bytes. Its subscriber ring has a 33-byte attachment slot, and an attachment
longer than its slot reads as none, so a safety frame reaches it with no
header at all (§7 "Data ID and header coverage", ruling (h); issue 3097). The table
said "ignored (extra attachment bytes)" until then.

No interoperability is broken: every sample is delivered. A sample with no CRC
is reported as unchecked, never as valid (§7 "What a subscriber is told"). On
a backend other than zenoh there is no row here: an image declaring `safety`
on one is refused at build time.

## 9. AUTOSAR E2E Comparison

AUTOSAR E2E defines 7 profiles (P01-P07) with varying protection:

| Feature       | AUTOSAR E2E P01                 | AUTOSAR E2E P02 | nano-ros E2E (proposed)               |
|---------------|---------------------------------|-----------------|---------------------------------------|
| CRC           | CRC-8 (8-bit)                   | CRC-8 (8-bit)   | CRC-32 (32-bit, stronger)             |
| Counter       | 4-bit (0-14)                    | 4-bit (0-14)    | 64-bit (i64, no rollover in practice) |
| Data ID       | 16-bit                          | 16-bit          | 16-bit implicit CRC seed (§7, phase-598) |
| Alive counter | Yes                             | Yes             | Yes (via sequence)                    |
| Timeout       | Configurable                    | Configurable    | Per-frame age against a stated bound (§7); arrival timeout is the deadline event |
| State machine | E2E_SM (init → valid → invalid) | Same            | Simpler (valid/invalid per message)   |

nano-ros E2E is stronger than AUTOSAR P01/P02 in CRC and counter width, but currently lacks the state machine and timeout features.

## 10. Future Extensions

### Freshness validation
Adopted: §7 "Per-frame freshness" (2026-12-03). It uses the platform wall clock, not a separate monotonic clock trait, because the attachment's stamp is on the wall clock.

### Source authentication
Ruled 2026-12-03 (§7 "Rulings"): a Data ID as an implicit CRC seed, not registration of expected GIDs. Specified in §7 "Data ID and header coverage" (phase-598).

### Watchdog supervision (AUTOSAR WdgM)
Separate from E2E protocol. Monitors execution flow:
- **Alive**: periodic heartbeat (already exists in Autoware MRM)
- **Deadline**: task completion within time bound
- **Logical**: execution follows expected control flow graph

### Safety bag invariants
Application-layer rules (acceleration bounds, steering rate limits) that can be formally verified with Verus. Independent of E2E protocol.

### Formal verification
CRC correctness, sequence tracking invariants, and `IntegrityStatus::is_valid()` are all candidates for Verus proofs.
