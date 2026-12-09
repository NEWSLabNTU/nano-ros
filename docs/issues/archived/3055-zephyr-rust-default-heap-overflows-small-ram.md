---
id: 3055
title: "A default Rust image on a 320 KB-RAM Zephyr board does not link: the default heap ignores the board's RAM"
status: migrated
type: bug
severity: medium
area: [cli, boards, zephyr, sizing]
related: [3049, phase-593]
found: 2026-11-30
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5787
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

## Ruling (2026-12-02, user): the derived floor stays, and this is a documented limitation

phase-593 makes an unstated Zephyr heap the RAM the link leaves free and keeps
the derived arm (RFC-0034 D9) as a link-time floor. On this board that does not
reach the acceptance above, and the user ruled to keep the floor as it is
rather than lower it to a measured need. A board whose rest-of-RAM arena falls
below the derived floor states `heap_bytes`. This issue stays open as the
record of that limitation.

The numbers, from phase-593's W0 survey (mr_canhubk3, 320 KiB SRAM, Zephyr
3.7.2). The arena under phase-593 is the survey's free RAM, plus the fixed
heap the image no longer carries, minus libc's new fixed arena (4 KiB) and up
to 16 B of alignment:

| Image | Free today | Heap today | Arena under phase-593 | Floor (+32 B slack) | Result |
| --- | --- | --- | --- | --- | --- |
| Rust talker | 12,456 B | 98,304 B (stated) | about 106,650 B | 114,688 B | refused at link, about 8 KB short |
| C++ talker | 11,456 B | 114,688 B (derived) | about 122,030 B | 114,688 B | links, about 7.3 KB over |

With libc at Zephyr's 16 KiB the Rust talker's arena would have been about
94 KB, and the C++ talker would also have been refused; that is why libc's
fixed arena is 4 KiB.

The floor is the derived param_services arm, 112 KiB (114,688 B). The need it
stands for is far lower: the measured Rust params peak is 45,840 B
(features' zephyr_rust_params on native_sim/native/64), about 70 KB with the
24,576 B headroom, and the default Rust talker peaked at 35,776 B on
mps2_an385. Lowering the floor to a measured need is the change the ruling
declined.

**What a user does.** The link refuses with:

```text
nros: the RAM this image leaves free is below its heap floor of 114688 bytes, so this board cannot take the default heap. State [image.<id>.knobs.memory] heap_bytes (or the board's [knobs.memory] heap_bytes) for a fixed arena that fits, or free RAM by lowering the statics.
```

and the image (or its board descriptor) states a size, as the workaround
above does: `heap_bytes = 98304` links at 96.20 % RAM.

## Measured on the board host, 2026-12-03 (Zephyr 4.4)

Link-only builds for `mr_canhubk3/s32k344` with an out-of-tree board
descriptor. Nothing was flashed: the board in reach is a live demonstration
unit.

| Image | Board conf | Heap | Statics | Free | Result |
| --- | --- | --- | --- | --- | --- |
| Rust talker | plain | unstated | 228,168 B | 99,512 B | refused by the floor, about 15.2 KB short |
| Rust talker | the demonstration unit's tuned conf | 98,304 B (stated) | | | RAM overflows by 36,176 B (main stack raised to 32,768 first; the conf's 16,384 is refused at configure) |
| C++ talker | the tuned conf | unstated | 248,888 B | 78,792 B | refused by the floor, 35,928 B short |

So on Zephyr 4.4 the survey above no longer holds. The workaround, a stated
98,304, links with the plain conf only if its statics are no larger than on
3.7, and the C++ talker no longer fits with an unstated heap. With the tuned
conf neither image links.

The largest RAM users with the tuned conf: zenoh's session table, 83,440 B, of
which the graph cache is 65,536; the conf's CTF tracing buffer, 53,248; the
shim's stacks, 20,480; the main stack; the rclcpp storage, 17,384; the
executor, 14,688. Without tracing both shortfalls would close (not measured).
The 128 KiB DTCM and the ITCM hold nothing.

The plain conf also had no entropy source (`z_impl_sys_rand_get` undefined),
unrelated to the heap. `-DNROS_STACK_FLOOR=OFF` did not skip the main-stack
floor at configure; that is GitHub #5348.

**Ruling (2026-12-03, user).** This board leaves phase-593 W5's acceptance and
stays here as a documented limitation. No graph-cache or DTCM work now.
