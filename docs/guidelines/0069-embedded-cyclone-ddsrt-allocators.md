---
guideline: 69
title: Embedded Cyclone allocates through `ddsrt_*`
category: B
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0069 — Embedded Cyclone allocates through `ddsrt_*`

## Rule

On embedded targets, Cyclone DDS's transient samples are allocated and
freed through `ddsrt_malloc`, `ddsrt_calloc` and `ddsrt_free`, never libc.

## Why

The RTOS heap is separate from libc's; a sample allocated by one and freed
by the other corrupts both.
