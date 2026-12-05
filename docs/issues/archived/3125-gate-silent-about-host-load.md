---
id: 3125
title: "A gate on an already-busy host says nothing about it, so a timeout reads as the PR's red"
status: resolved
resolved: 2026-12-05
type: bug
area: [ci]
severity: low
found: 2026-12-05
related: [3124]
---

## What happens

A gate started on a host that is already busy runs exactly as on an idle one,
and its log never mentions the load. On newslab-142 (80 CPUs, 1-minute load
25–40 from other users' work with no gate running, measured 2026-12-05), three
full gates in a row timed out `build::check::workspace-all` at 2400 s. The
first diagnosis blamed the PR under test (a `platform.c` change), then a
missing compile cache, before a solo run (545 s) and a read-only look at the
host's processes found the cause.

The only clue in the gate log was the load sampler's report at the very end:
"the busiest sample (133 runnable), by owner … `!ros2 64`, `!python 10`".
It names commands but not users, and comes after the verdict, not before.

## Fix

`scripts/build/gate-host-share.py`, at the gate's start (see issue 3124 for
where it runs), checks load1. Above nproc / 2 it prints:

```
gate host share: WARNING -- this host is already busy (load1 45.0 > 40, half of
80 CPUs). Long lanes may run past their timeout; a red here can be the host's.
Top runnable, by user and command (issue 3125):
    <user> <comm> ~<runnable threads>
```

It reports only the owner's user name and the kernel's `comm` for each
runnable thread, from `/proc/<pid>/task/<tid>/stat` and the process
directory's uid. It never reads or prints arguments, paths or the environment
of another user's process: on a shared host those belong to other people. The
self-test holds that only `user comm count` reaches the log.

It is a warning by default. `NROS_GATE_MAX_LOAD=<n>` makes it a refusal
(exit 3, "no gate ran") when load1 is above `<n>`, opt-in like
`NROS_GATE_MIN_FREE_GIB`. Refusing by default would stop the one host that has
to share. A malformed value refuses and names itself.
