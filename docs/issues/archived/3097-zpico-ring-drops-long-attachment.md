---
id: 3097
title: "A zenoh receiver without safety loses the header of every frame from a safety publisher"
status: migrated
type: bug
area: rmw-zenoh
related: [phase-598]
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5790
---

## What happens

The zenoh-pico subscriber ring copies each sample's attachment into a fixed
per-slot buffer, and an attachment longer than the slot is not copied at all:
the slot records length 0 (`zpico_ring_push`, `zpico.c`, the `att_len <=
r->att_stride` test). The slot is 33 bytes in an image built without safety
and 37 with it.

A publisher built with safety sends a 37-byte attachment (the 33-byte RMW
header and a CRC). A nano-ros receiver built without safety therefore gets
every such frame with no attachment: no sequence number and no source
timestamp. Its message info and its contract age monitor see none.

RFC-0028 §8 said the receiver ignores the extra bytes. It does not; §8 was
corrected 2026-12-03.

## The fix (ruled 2026-12-03, GitHub #5358 question (h))

- A receiver **without** safety keeps the first slot's worth of a longer
  attachment (the 33-byte header), so it reads the sequence number and the
  timestamp of a safety frame.
- A receiver **with** safety keeps the drop. A tail it does not know (a
  later CRC-input version) must read as unchecked, not be parsed as the old
  CRC.

It lands on its own, outside the CRC-input revision (phase-598 W1).

## Acceptance

A unit test through the ring: a 37-byte attachment pushed into a 33-byte slot
reads back its 33-byte prefix; a 38-byte attachment pushed into a safety
receiver's slot still reads as none. A safety publisher paired with a
receiver built without safety delivers the sequence number and timestamp.
