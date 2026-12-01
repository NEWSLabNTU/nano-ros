---
guideline: 121
title: Read Zephyr's merged configuration before editing a conf
category: B
status: active
source: []
gate:
- kconfig-overridden-values
- nsos-single-source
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

## How to apply

native_sim's network is the `nros-nsos` snippet, named by the board
package and applied on every road (issue 2157). nano-ros knobs never go in a conf
at all (GL-0022).
