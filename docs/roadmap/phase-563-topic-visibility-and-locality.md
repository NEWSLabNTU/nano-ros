# Phase 563 — Topic visibility and locality: an image-internal topic leaves the wire

**Status (2026-12-04). OPEN.** W0 DONE; W2 (Tier 1, opt-in per image) IN
PROGRESS: zenoh, XRCE and `from_intra_process` done, Cyclone DDS next; W1, W3
and W4 BLOCKED on the rlm release that ships `visibility`, `closed` and
`locality()`.

Implements [RFC-0125](../design/0125-topic-visibility-and-locality.md).
Opened by phase-555 W3: the RFC had decisions and W0 done but no phase. Tier 1
does not need the rlm grammar (RFC-0125 D2 and Decision 1: it is opt-in per
image), so it starts now, and the grammar-dependent items wait for rlm.

## Why

Every endpoint an image declares costs a wire entity: a publisher slot, a
liveliness token, a slice of the sizing descriptor's wire bound. It also
sends on the wire whether or not anything off the image listens. A topic
whose publisher and subscribers all sit in one image needs none of that.
RFC-0125 removes it in two tiers. Tier 1 keeps the endpoint and stops the wire
send while no remote subscriber is matched. Tier 2 compiles the wire side out
for a topic the contract declares closed and local.

## Work items

### W0 -- The zenoh mechanism

- **Status:** DONE (2026-11-10, RFC-0125 D2; W0 findings on #3372)

zenoh-pico's publisher write filter (`z_publisher_put`, needs only
`Z_FEATURE_INTEREST`, on for every target) already skips the wire while
nothing matches. A Tier-1 publisher is declared with `Z_LOCALITY_REMOTE` so a
same-image subscriber does not count as a match, and the backend delivers to
same-image subscribers itself.

### W2 -- Tier 1: matched-only wire publish, opt-in per image

- **Status:** OPEN (2026-12-04: zenoh, XRCE and `from_intra_process` done;
  Cyclone DDS open)

`[image.<id>.knobs.rmw] matched_only_wire = true` turns it on for one image
(the registry knob `rmw.matched_only_wire`, env `NROS_RMW_MATCHED_ONLY_WIRE`,
Kconfig `CONFIG_NROS_RMW_MATCHED_ONLY_WIRE`; RFC-0125 Decision 1, whose
`[image.<id>] matched_only_wire` predates the knob grammar); the default stays
off until W2's measurements justify it.

Done on zenoh (2026-12-04):

- The C shim declares every publisher `Z_LOCALITY_REMOTE` under
  `ZPICO_MATCHED_ONLY_WIRE` and, before each wire put, puts the same sample
  (a cloned payload, the same attachment) with `Z_LOCALITY_SESSION_LOCAL`,
  which zenoh-pico delivers to the same-image subscribers and never sends.
  A put with no declared publisher (the on-demand writers) has no write
  filter, so it is unchanged. The define reaches the cargo road through
  `nros-zpico-build`, and both Zephyr lanes through the resolved knob.
- `from_intra_process`: `nros_core::MessageInfo` carries it. zenoh compares
  the attachment's gid against a process-wide table of this image's own
  publisher gids (`shim/local_gids.rs`): zenoh-pico drops its own
  local/remote fact before the sample callback, and a gid is a hash, so the
  zid cannot be read back out of it. Cyclone's value, already computed in C,
  now crosses the cffi bridge. C and C++ read it.
- XRCE refuses the knob at build (`nros-rmw-xrce-cffi`'s build script), on
  every road.
- Acceptance, `matched_only_wire_publishes_locally_until_a_remote_subscriber_matches`
  (`zenoh_integration`, the `matched_only` lane of `test-zpico-multisession`;
  the publishing session reaches its router through a byte-counting relay).
  Measured on host, 3 runs alike: 200 samples of 256 B with no remote
  subscriber, every one received by the same-image subscriber in order with
  `from_intra_process` set, **0 B sent** (the same run on a default build
  sends 60,476 B and fails); a remote subscriber then receives its **first
  sample 59 ms** after declaring. `a_sample_from_this_image_reports_from_intra_process`
  holds the flag on the default build.

- **zenoh:** declare the image's publishers with `Z_LOCALITY_REMOTE` and
  deliver to same-image subscribers in the backend. `REMOTE` turns off
  zenoh-pico's own session-local loopback for that publisher, so the
  backend's local delivery must reach every same-image subscriber.
- **Cyclone DDS:** already matched-only by construction (RFC-0125 D2, as
  amended 2026-12-04): a writer with no matched remote reader sends
  nothing, and same-participant delivery is local. No code change; the
  pair test proves it by counting the writer's DATA submessages in
  Cyclone's own trace, with a negative control.
- **XRCE:** not available (the agent owns matching); the image says so when
  the key is set, rather than ignoring it.
- **uORB:** board-local by construction; nothing to do.
- A sample delivered locally sets `from_intra_process` (in the ABI and the
  C++ message info today; no backend sets it).

**Acceptance:** per backend, a pair test of an image with the key set: a
same-image subscriber receives every sample with no remote peer attached;
the wire carries nothing until a host subscriber matches; then the host
subscriber receives. The test records the delay before the first remote
sample and the wire traffic saved, which is the evidence for changing the
default.

### W1 -- Consume `visibility`, `closed` and `locality()`

- **Status:** BLOCKED (the rlm release that ships the visibility grammar; not tagged)

Read the model's `visibility` and `closed`, and call rlm's
`locality(model, placement, grouping)` with nano-ros's own grouping, the image
layout `nros configure` resolves (RFC-0125 D1). Carry the class into the
entity inventory.

### W3 -- Tier 2: local-only endpoints

- **Status:** BLOCKED (W1)

Codegen emits a local-only endpoint for a non-public, closed, local topic: no
wire declaration, no liveliness token, no pool slot, no wire bound in the
sizing descriptor (RFC-0125 D3).

**Acceptance:** one image's static RAM before and after (`just mem-report`),
and a pair test that a host tool cannot see a Tier-2 topic while an exported
one still delivers.

### W4 -- `--expose`, the locality report, the refusals

- **Status:** BLOCKED (W1 and W3)

`nros run --expose <scope>` (RFC-0125 D5), the per-image locality table beside
the sizing descriptor (D6), and the `nros configure` refusals for
`export-violated` and the `closure-unknown` notice (D4).
