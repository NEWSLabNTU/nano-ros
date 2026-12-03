# Phase 598 — E2E Data ID and header coverage

**Status (2026-12-03). OPEN: the RFC amendment is ruled; no work item started.**
Implements the "Data ID and header coverage" amendment of
[RFC-0028](../design/0028-e2e-safety-protocol-integration.md) §7 (2026-12-03).
The second of three pieces split from GitHub #5310 (E2E protection gaps for safety
consumers), after [phase-597](phase-597-e2e-frame-freshness.md) (per-frame freshness).
A carrier on Cyclone DDS follows as its own phase.

## Why

The CRC covers the payload alone. Nothing detects a frame from the wrong source on a
topic (masquerade, insertion), and nothing detects a corrupt header: a flipped sequence
number reads as a gap or pushes the tracker ahead, and a flipped timestamp gives a wrong
age. AUTOSAR E2E P01/P02 cover both with a Data ID folded into the CRC and a CRC over
the header.

## Rulings (2026-12-03)

- **(c)** The Data ID is an implicit CRC seed: no wire field.
- **(d)** A mismatch in the CRC input's version is refused; no migration acceptance.

- **(e)** A version 1 frame reads `crc_valid = None`, as from a publisher without safety.
- **(f)** An unstated Data ID is `0`; two unset ends match, which the book says gives no
  masquerade protection.
- **(g)** A failing CRC does not advance the tracker.
- **(h)** A receiver without safety keeps the attachment prefix; a safety receiver keeps the
  drop. A separate fix, issue 3097, outside this phase.

(c) and (d) were ruled on GitHub #5310; (e) to (h) on GitHub #5358.

## Work items

### W1 — The wire revision

- **Status:** OPEN

- The safety tail becomes `[crc32:4][version:1]`, version 2, and the CRC covers
  `data_id ‖ header ‖ version ‖ payload`, with the Data ID fixed at `0`.
- One encoder and one decoder for the tail, in `nros-rmw-zenoh`. The encoder replaces
  the three publish sites that compute `crc32(payload)` today (`publisher.rs` ×2,
  `node_topic.rs`), the decoder the check in `validate_attachment`, and the tests build
  their attachments with the encoder. The subscriber ring's attachment slot grows to 38 bytes, and
  the transient-local retention slot with it.
- A version 1 or unknown-version tail reads `crc_valid = None`; a failing CRC does not
  advance the tracker.
- Verification: the ghost model states that a failing CRC leaves the tracker unchanged.

Acceptance: unit tests through real attachment bytes for each row of the amendment's
receiver table; a frame with a flipped header byte fails its CRC; the tracker does not
move on a failing CRC. A two-process check that a version 2 frame still reaches ROS 2's
`rmw_zenoh` and a nano-ros receiver built without safety.

### W2 — Stating the Data ID

- **Status:** OPEN

- `TopicInfo::data_id`, set by the executor from the endpoint.
- Rust: `.safety().data_id(id)` on the typed subscription and publisher builders.
- C: `data_id` in the two reserved bytes of `rcl_subscription_options_t` and
  `rcl_publisher_options_t` (no size change).
- C++: `data_id` after `max_age_ms` in `nros_cpp_subscription_options_t`, and an options
  struct for `nros_cpp_publisher_create`.

Acceptance: a subscription and a publisher stating different Data IDs report
`crc_valid = Some(false)`, and the same Data ID reports `Some(true)`, on each language's
path.

### W3 — The contract's Data ID

- **Status:** OPEN

An endpoint row in the contract may state `data_id`; it is the default for an endpoint
that states none, as the contract `max_age` is for freshness (phase-597 W2).

### W4 — Docs and a live check

- **Status:** OPEN

The book's safety page: the Data ID, what `0` does not protect, and that a system moves
both ends to version 2 together. A two-process check with mismatched Data IDs.
