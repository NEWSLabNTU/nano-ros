---
guideline: 103
title: A vendored submodule's pin moves only with a stated reason
category: G
status: active
source: []
gate: convention
nets: []
incidents:
- 609
since: 2026-12
---

# GL-0103 — A vendored submodule's pin moves only with a stated reason

## Rule

A vendored third-party submodule (cyclonedds, zenoh-pico, the RTOS kernels…)
is never moved to "latest"; it moves only with a stated reason, after reading the
index and RMW pin notes.

## Why

Cyclone tracks the version ROS ships; moving off it stops interoperating
(the class issue 0609 measured for the router).

## How to apply

A submodule we author is the other case (GL-0101).
