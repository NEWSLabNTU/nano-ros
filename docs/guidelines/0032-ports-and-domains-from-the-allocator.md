---
guideline: 32
title: Ports and ROS domains come from the one allocator
category: E
legacy:
- E8
status: active
source: []
gate:
- test-domain-assignment
nets:
- git grep -nE 'tcp/[0-9.]+:(7[0-9]{3}|17[0-9]{3})' -- packages/testing/nros-tests/tests
incidents: []
since: 2026-12
---

# GL-0032 — Ports and ROS domains come from the one allocator

## Rule

Test ports and ROS domains come from the single allocator
(`nros_tests::alloc`, the fixtures.toml derived columns), deterministic and
injective across the matrix. A nextest serialization group names the
exclusive resource it guards.

## Why

Lanes parallelize by construction only if no two can pick the same port;
shared ports are an allocator bug, not a serialization case.

## How to apply

A port literal in a test body that hand-mirrors a fixtures.toml bake is a
finding.
