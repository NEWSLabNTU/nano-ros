---
id: 3055
title: "A default Rust image on a 320 KB-RAM Zephyr board does not link: the default heap ignores the board's RAM"
status: open
type: bug
severity: medium
area: [cli, boards, zephyr, sizing]
related: [3049, phase-593]
found: 2026-11-30
---

**Found by** NXP 175's hardware run of PR #5130 on an MR-CANHUBK344
(`mr_canhubk3/s32k344`, 320 KB RAM, Zephyr 3.7.2), an out-of-tree board
descriptor.

## What happens

`nros new <ws> --board mr-canhubk3-zephyr --template talker` (Rust, the
default) does not link:

```text
region `RAM' overflowed by 3928 bytes
```

The image's heap (`CONFIG_NROS_MEMORY_HEAP_BYTES`) defaults to 116,432 B.
The talker template declares parameter services, so the heap is the derived
value, `default -1 if NROS_CAPABILITY_PARAM_SERVICES` in `zephyr/Kconfig`.
Lowering the main stack instead is refused, correctly: `nros:
CONFIG_MAIN_STACK_SIZE=16384 is below the 32768 bytes a Rust nano-ros image
needs on this board`.

Stating the heap fixes it:

```toml
[image.zephyr.knobs.memory]
heap_bytes = 98304     # RAM 315,224 B used, 96.20 %
```

## Why it is a defect

The default does not depend on the board, so a board with less RAM than the
in-tree Zephyr boards gets a default that cannot fit. The first image a user
builds on such a board fails at link with a number that names no knob. The
board's RAM is a fact its devicetree states, so the default can be derived
from it.

## Direction

Derive the default heap from the board's RAM (what the rest of the image
leaves free), never a fixed number. Where what the image needs does not fit
the RAM, refuse before the link, naming `heap_bytes` and the numbers.

## Acceptance

On a 320 KB-RAM Zephyr board (the MR-CANHUBK344, or a descriptor stating
that RAM), the default Rust talker links with no `heap_bytes` stated. This
is the regression case.
