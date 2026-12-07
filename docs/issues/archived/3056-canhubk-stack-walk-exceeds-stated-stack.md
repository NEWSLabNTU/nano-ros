---
id: 3056
title: "On the MR-CANHUBK344 the stack-floor walk says both default images will overflow their stack, and the C++ one boots"
status: duplicate
duplicate_of: 2658
type: bug
severity: medium
area: [tooling, stack-floor, zephyr]
related: [2400, 2658, 2982]
found: 2026-11-30
---
**Duplicate of [issue 2658](../2658-stack-floor-walk-over-estimates-graph-and-param-images.md)** (2026-12-07): folded there when the issues
were reconciled before the move to GitHub. The text below is kept as filed.


**Found by** NXP 175's hardware run of PR #5130 on an MR-CANHUBK344
(`mr_canhubk3/s32k344`, Zephyr 3.7.2, an out-of-tree board descriptor). The
images were the default talker templates.

## What happens

The post-link stack-floor walk warns on both images:

- Rust: `stated stack 32768 B; the walk reached at least 60220 B from
  rust_main ... WILL overflow`.
- C++: 16384 B stated; the walk reached at least 77892 B.

The C++ image boots and runs on the board, and the Rust image boots up to
its zenoh session open (the bench has no router link). So either the walk
over-states the C++ image's need by close to 5x, or the image overflows
without symptoms so far. A run that measures the high-water mark on the
board would tell the two apart.

## How it relates to other issues

- **2400:** the Rust image's 32 KiB is the hand-set floor that issue names
  (`fallback_rust_main_stack`). It is not derived from the frames the thread
  runs.
- **2658:** the walk over-estimates images that declare parameters or query
  the graph, and the talker template declares parameter services.
- **2982:** a refused walk warns of a certain overflow along a path through
  type-bound indirect calls, seen on another NXP part (S32Z).

This report adds a third Zephyr board, an out-of-tree one, with both numbers
for the default templates. It may be a symptom of 2658 or 2982 rather than a
separate defect.

## Acceptance

On the MR-CANHUBK344, the walk's number for each default template agrees
with a measured high-water mark: either the warning goes away, or the
stated stack is raised to what was measured.
