---
guideline: 142
title: Pin both sides of a DDS pair to loopback, or neither
category: E
status: active
source: []
gate:
- dds-isolation-symmetry
nets: []
incidents:
- 1009
- 1137
- 741
since: 2026-12
---

# GL-0142 — Pin both sides of a DDS pair to loopback, or neither

## Rule

An interop test pins both sides of a DDS pair to loopback through the
profile file the harness writes (`dds_isolation`, `apply_to_command` for our
side), or neither. It never relies on `ROS_LOCALHOST_ONLY`.

## Why

`ROS_LOCALHOST_ONLY` reaches ROS processes only, so it isolates one side and
measures 0/15 (issue 1009); our own bare `Command` had no pin and every Cyclone
pair ran half-pinned (issue 1137). A foreign server on another host cost issue
0741 five wrong diagnoses.

## How to apply

`useBuiltinTransports` stays false. Docker peers cannot read a host profile,
so those pairs stay symmetric-unpinned. Opt out with `NROS_DDS_ALLOW_LAN=1`.
