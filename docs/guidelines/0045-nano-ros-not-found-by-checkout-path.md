---
guideline: 45
title: nano-ros is found by `find_package`, never by a checkout path
category: G
legacy:
- G2
status: active
source:
- rfc-0103
gate:
- repo-dir-readers
nets:
- git grep -n 'NROS_REPO_DIR' -- 'examples/**/README.md'
incidents:
- 1280
- 1641
since: 2026-12
---

# GL-0045 — nano-ros is found by `find_package`, never by a checkout path

## Rule

No README, script or build file has the user export `NROS_REPO_DIR` (or
the retired `NANO_ROS_ROOT`) or reads one from the environment. nano-ros is
found by `find_package(nano_ros)` with the `nano_ros_ROOT` hint, the `nros`
binary's own SDK root, or a module locating itself by
`CMAKE_CURRENT_LIST_DIR`.

## Why

RFC-0103 D6 retired both variables as inputs (issues 1280/1641).

## How to apply

Code reads are gated; docs are not, so read them.
