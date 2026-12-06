---
guideline: 90
title: Kill only PIDs you started, never by pattern
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0090 — Kill only PIDs you started, never by pattern

## Rule

Kill only processes you started, by the PID you recorded when you started
them. Never kill by pattern (`pkill`, `pkill -f`, `killall`) on a shared host.

## Why

A pattern matches processes you did not start. On a host where several
sessions run gates, it kills another session's run. It can also match the
wrapper shell running it: an agent shell running `zsh -c 'bash -c "… just check
…"'` killed itself with exit 144.
