---
guideline: 20
title: The user API's shape follows standard ROS
category: C
legacy:
- C6
status: active
source:
- rfc-0018
- rfc-0019
- rfc-0044
- rfc-0048
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0020 — The user API's shape follows standard ROS

## Rule

The C, C++ and Rust user surfaces mirror rclc, rclcpp and rclrs, and the
CMake surface mirrors ament. A nano-ros addition is fine; a rename or reshape
of a standard concept is not, nor is signature drift between the three
languages for one concept.

## Why

A ROS developer's knowledge transfers only if the names and call shapes
are the ones they know.

## How to apply

Sample `packages/api/nros-cpp/include/rclcpp*/` against the rclcpp class
list, `packages/api/nros-c/include/{rcl,rclc,…}/` against rclc (the C user
surface is rclc-only since phase-501), the `nros`/`nros-node` public API
against rclrs, and `cmake/NanoRosVerbs.cmake` against the ament verbs. The
recorded differences are reviewed in phase-515; start there.
