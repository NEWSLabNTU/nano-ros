---
guideline: 90
title: Kill by PID, not by `pkill -f` on your own command line
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0090 — Kill by PID, not by `pkill -f` on your own command line

## Rule

Kill a process by its PID, or by a pattern the current command line cannot
contain; never `pkill -f` a pattern your own shell's command string holds.

## Why

`pkill -f` matches the wrapper shell running it: an agent shell running
`zsh -c 'bash -c "… just check …"'` killed itself with exit 144.
