---
guideline: 76
title: Verbs take an explicit `SOURCES` keyword
category: A
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0076 — Verbs take an explicit `SOURCES` keyword

## Rule

A CMake verb accepts an explicit `SOURCES` keyword, and a new multi-value
keyword is added so positional sources cannot follow it unseen.

## Why

`cmake_parse_arguments` swallows positional arguments after a multi-value
keyword: `nano_ros_add_node(n CALLBACK_GROUPS g src/A.cpp)` loses the
source.
