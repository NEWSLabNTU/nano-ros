---
guideline: 137
title: An entity-creation allocation with an error return is fallible
category: B
status: active
source: []
gate: convention
nets: []
incidents:
- 1551
- 589
since: 2026-12
---

# GL-0137 — An entity-creation allocation with an error return is fallible

## Rule

An allocation in an entity-creation path that has an error return goes
through `nros_rmw::fallible::try_box` and returns `BAD_ALLOC`; it is never an
infallible Rust allocation.

## Why

An infallible allocation that fails reaches std's OOM handler, whose stderr
write is issue 0589's recursion on Zephyr: a stack overflow with no message
(issue 1551 lists the sites still excluded).

## How to apply

On Zephyr the heap that runs out is `CONFIG_NROS_ZEPHYR_HEAP_SIZE` (the rlsf
arena behind `nros_platform_alloc`), not `CONFIG_HEAP_MEM_POOL_SIZE` or the libc
arena. `CONFIG_NROS_HEAP_EXHAUSTION_IS_FATAL` halts on the rest.
