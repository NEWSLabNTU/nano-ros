---
guideline: 143
title: A graph-reading `ros2` query runs with `--no-daemon`
category: E
status: active
source: []
gate:
- ros2-daemon-queries
nets: []
incidents:
- 1333
since: 2026-12
---

# GL-0143 — A graph-reading `ros2` query runs with `--no-daemon`

## Rule

A graph-reading `ros2` query is built with `nros_tests::ros2::ros2_query_cmd`,
which passes `--no-daemon`.

## Why

The daemon is keyed on `ROS_DOMAIN_ID` alone, so its discovery config is
whoever started it: a live node reads as `Node not found` (issue 1333).

## How to apply

`ros2 action list` rejects the flag; `unique_ros_domain_id` defends it by
refusing a domain whose daemon port is bound. Not `ros2 daemon stop`.
