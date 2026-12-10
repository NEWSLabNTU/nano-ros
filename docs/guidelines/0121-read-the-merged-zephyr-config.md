---
guideline: 121
title: Read Zephyr's merged configuration before editing a conf
category: B
status: active
source: []
gate:
- kconfig-overridden-values
- nsos-single-source
- board-conf-first
- zephyr-board-conf-order
nets: []
incidents:
- 876
- 2157
- 2140
since: 2026-12
---

# GL-0121 — Read Zephyr's merged configuration before editing a conf

## Rule

Before editing a Zephyr conf, read the build's own "Merged configuration"
lines. A per-board fact goes in the board package (a snippet it names), never in
a leaf's `boards/<board>.conf`.

## Why

Zephyr merges fragments last-wins, so a leaf value a later fragment also
sets is dead (issue 0876). Whether a leaf's `boards/` file merges at all depends
on the road: only when `CONF_FILE` is unset. A fix in the wrong file changes
nothing.

The order on every road is: the board package's `prj.conf` and
`boards/<board>.conf` first, then the application's `prj.conf` and its
`boards/<board>.conf`, then the image's `os_config` fragments. So the
application overrides its board, and an image fragment overrides both
(#6107: the board package used to merge after the application and win).
Devicetree overlays follow the same order (#6121): the board package's
overlay, then the application's `boards/<board>.overlay` or `app.overlay`,
then the image's own overlays.

## How to apply

native_sim's network is the `nros-nsos` snippet, named by the board
package and applied on every road (issue 2157). nano-ros knobs never go in a conf
at all (GL-0022).
