---
rfc: 0028
title: "E2E Safety Protocol Integration Analysis"
status: Stable
area: rmw-wire
since: 2026-02
last-reviewed: 2026-12-03
implements-tracked-by: [phase-35, phase-597]
supersedes: []
superseded-by: null
---

# E2E Safety Protocol Integration Analysis

> Date: 2026-02-14
> Prerequisite: `docs/research/safety-critical-platform-study.md`
> Status: Implemented by phase-35 (`docs/roadmap/archived/phase-35-safety-hardening.md`, Complete), on zenoh only. §7 records what was built (amended 2026-11-13).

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

Amended 2026-12-03 (phase-597).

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
  older than the bound, or of unknown age, is `stale`, and `is_valid()`
  requires `!stale`. With no bound, nothing is stale and `is_valid()` means
  what it did before. One rule decides it, `IntegrityStatus::judged_against`.
- **Where the bound comes from.** A subscription states it
  (`.safety().max_age(ms)` on the typed builder). One that states none takes
  its topic's contract `max_age` (the age-monitor row), so a contracted
  endpoint refuses per frame what its monitor reports per window. The
  executor holds the bound and judges the age the backend reports, on every
  validated callback path (Rust typed, Rust raw, C/C++ callback). A
  `SafetyValidator` used directly takes it with `set_max_age`. C and C++
  state it in the subscription options (`rcl_subscription_options_t::max_age_ms`,
  `rclcpp::SubscriptionOptions::max_age_ms`; `0` = none of its own), a
  field appended so every earlier field keeps its offset. The polling takes
  have no executor and so no contract row; they report `age_ms` and leave
  the comparison to the caller.
- **Arrival timeouts are not this.** "Nothing arrived for N ms" is the
  deadline QoS event's job. A per-frame verdict judges a frame that did
  arrive.
- C and C++ carry the same two facts: `age_ms` (`-1` when unknown) and
  `stale`.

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

(c) and (d) land with the CRC-input revision (Data ID and header coverage),
a later amendment to this section.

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
| nano-ros (safety)    | nano-ros (no safety) | Ignored (extra attachment bytes) | Not tracked | Works, no protection |
| nano-ros (safety)    | ROS 2 (rmw_zenoh)    | Ignored (extra attachment bytes) | Not tracked | Works, no protection |
| nano-ros (no safety) | nano-ros (safety)    | `crc_valid: None`                | Tracked     | Delivered, `is_valid()` false |
| ROS 2 (rmw_zenoh)    | nano-ros (safety)    | `crc_valid: None`                | Tracked     | Delivered, `is_valid()` false |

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
| Data ID       | 16-bit                          | 16-bit          | 128-bit GID (stronger)                |
| Alive counter | Yes                             | Yes             | Yes (via sequence)                    |
| Timeout       | Configurable                    | Configurable    | Per-frame age against a stated bound (§7); arrival timeout is the deadline event |
| State machine | E2E_SM (init → valid → invalid) | Same            | Simpler (valid/invalid per message)   |

nano-ros E2E is stronger than AUTOSAR P01/P02 in CRC and counter width, but currently lacks the state machine and timeout features.

## 10. Future Extensions

### Freshness validation
Adopted: §7 "Per-frame freshness" (2026-12-03). It uses the platform wall clock, not a separate monotonic clock trait, because the attachment's stamp is on the wall clock.

### Source authentication
Ruled 2026-12-03 (§7 "Rulings"): a Data ID as an implicit CRC seed, not registration of expected GIDs.

### Watchdog supervision (AUTOSAR WdgM)
Separate from E2E protocol. Monitors execution flow:
- **Alive**: periodic heartbeat (already exists in Autoware MRM)
- **Deadline**: task completion within time bound
- **Logical**: execution follows expected control flow graph

### Safety bag invariants
Application-layer rules (acceleration bounds, steering rate limits) that can be formally verified with Verus. Independent of E2E protocol.

### Formal verification
CRC correctness, sequence tracking invariants, and `IntegrityStatus::is_valid()` are all candidates for Verus proofs.
