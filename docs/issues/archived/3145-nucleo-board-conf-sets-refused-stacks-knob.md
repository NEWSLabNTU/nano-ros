---
id: 3145
title: "The Nucleo-F767ZI board's `prj.conf` sets `CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM`, a registry knob the configure refuses in a conf file"
status: resolved
type: bug
severity: high
area: [boards, zephyr, build]
related: [2790]
found: 2026-12-07
resolved: 2026-12-07
---
## Seen

The `renode-nucleo` probe track fails at step 50, the west configure of the
Nucleo-F767ZI starter (`book/src/starters/nucleo-f767zi.md`). It was run on
2026-12-07 for an unrelated book PR whose only change on that page is prose,
so the failure is main's. The configure stops with:

    packages/boards/nros-board-nucleo-f767zi-zephyr/prj.conf: CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM=y
      -> `[image.zephyr.knobs.zephyr] stacks_in_dtcm = true` in system.toml

raised by `_nros_image_kconfig_refuse_conf_knobs` in
`zephyr/cmake/nros_image_kconfig.cmake`. The board's own `prj.conf` is one
of the conf files the image merges, so every image on this board hits it.
The `renode-nucleo-rust` and `renode-nucleo-cpp` tracks build the same
board; their results were still pending when this was filed.

Not yet reproduced by hand on a bare main checkout: the inference is that
neither the refusal, the registry nor the board conf differs from main in
the PR that was probed.

## Cause

Three commits, in order:

1. `f6250458cc` (phase-484 W5b, 2026-10-12) added the refusal: a Kconfig
   symbol that is a knob-registry row has no prompt, so a conf file that
   sets it is refused, naming where the value belongs.
2. `cefdcbc1fb` (phase-581 W9, 2026-11-20 17:36) made 56 hand-written
   `zephyr/Kconfig` settings registry rows, `NROS_ZEPHYR_STACKS_IN_DTCM`
   among them. From then on the refusal covers it.
3. `3b6959ca7f` (the issue 2790 fix, 2026-11-21 09:58) added
   `CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM=y` to the board's `prj.conf`, after
   the knob had become refused. No merge-gating lane configures a Nucleo
   image, so nothing stopped it.

## Fix

A board states a knob in a top-level `[knobs.<group>]` of its
`nros-board.toml` (RFC-0103 D6); the file already has a `[knobs.entity]`
table. Move the setting there as `[knobs.zephyr] stacks_in_dtcm = true`,
keep the comment explaining why the stacks go to DTCM (issue 2790), and
drop the line from `prj.conf`. Then rerun `just probe renode-nucleo`,
`renode-nucleo-rust` and `renode-nucleo-cpp`.

Swept on filing: every tracked `.conf` under `packages/boards/` against the
Kconfig symbols in `cmake/NanoRosKnobRegistry.cmake`. This line is the only
one.

## Resolution (2026-12-07)

The board states the knob where RFC-0103 D6 puts a board's knobs:
`[knobs.zephyr] stacks_in_dtcm = true` in
`packages/boards/nros-board-nucleo-f767zi-zephyr/nros-board.toml`, which the
Zephyr road renders as a Kconfig default, so an image may still override
it. The `prj.conf` line is gone; a comment there points at the board
descriptor, and the issue 2790 reasoning moved with the setting.

Proof: on 2026-12-07, host 133 ran the installed probe track for
`renode-nucleo`, `renode-nucleo-rust` and `renode-nucleo-cpp` against main
`f17ceef4a5` plus this fix plus the book change that edits the Nucleo
starter page, with a release asset built fresh from that tree. All three
passed: setup, build and run in Renode, with no nano-ros checkout on the
host. Before the fix all three stopped at step 50, the west configure.
