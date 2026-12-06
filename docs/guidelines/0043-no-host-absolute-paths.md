---
guideline: 43
title: No build-host absolute paths in sources
category: G
legacy:
- G2
status: active
source:
- rfc-0075
gate:
- absolute-paths
nets:
- git grep -nE '/home/|/Users/' -- packages examples cmake zephyr
incidents: []
since: 2026-12
---

# GL-0043 — No build-host absolute paths in sources

## Rule

No source, CMake file or config bakes a build-host absolute path
(`/home/…`, `/Users/…`).

## Why

It works on one machine only. `/opt/ros` in the router resolver is
legitimate (RFC-0075).
