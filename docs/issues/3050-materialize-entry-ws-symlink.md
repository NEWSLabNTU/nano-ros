---
id: 3050
title: "`nros materialize zephyr` fails on the generated entry's `_ws` directory symlink"
status: open
type: bug
severity: low
area: [cli, zephyr]
related: [phase-578]
found: 2026-11-30
---

## What happens

Measured by NXP 175, main 79cc597954, on a Zephyr image of an out-of-tree
board: the generated entry directory holds a `_ws -> ../../..` directory
symlink, and `nros materialize zephyr` refuses it:

```text
Error: copying .../build/zephyr-zenoh/zephyr_entry
Caused by: the source path is neither a regular file nor a symlink to a regular file
```

## Direction

The copy treats a symlink to a directory the entry generator itself wrote
as a link to keep (or to re-point inside the materialized tree), not as an
error. Check whether the board matters at all: the symlink comes from the
generator, so an in-tree Zephyr board likely hits it too.

## Acceptance

`nros materialize zephyr` succeeds on a generated Zephyr entry, and the
materialized project builds.
