---
guideline: 112
title: A Zephyr west leaf's build-dir name is one the manifest models
category: E
status: active
source: []
gate:
- west-leaf-vocabulary
nets: []
incidents:
- 1016
since: 2026-12
---

# GL-0112 — A Zephyr west leaf's build-dir name is one the manifest models

## Rule

A Zephyr west leaf is routed by a build-directory name the fixture
manifest models; a test resolves it through `require_west_leaf_in_lane`.

## Why

The lookup fails open: an unmodelled name is built by no lane, skippable
by none, and its STALE verdict looks like a cell that ran and failed (issue 1016;
19 dead spellings existed).
