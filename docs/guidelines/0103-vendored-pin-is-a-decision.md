---
guideline: 103
title: A vendored submodule's pin is a decision, not a lag
category: G
status: active
source: []
gate: convention
nets: []
incidents:
- 609
- 409
since: 2026-12
---

# GL-0103 — A vendored submodule's pin is a decision, not a lag

## Rule

A vendored third-party submodule (cyclonedds, zenoh-pico, the RTOS kernels…)
is never moved to "latest"; it moves only with a stated reason, after reading the
index and RMW pin notes. A submodule we author tracks its latest `main`.

## Why

Cyclone tracks the version ROS ships; moving off it stops interoperating
(the class issue 0609 measured for the router).

## How to apply

Whatever the kind, a submodule BEHIND the recorded pointer is fixed with `git
submodule update <path>`. After advancing `play_launch`, run `just
setup-launch-resolve` and `just check submodule-pinned-locks` (issue 0409).
