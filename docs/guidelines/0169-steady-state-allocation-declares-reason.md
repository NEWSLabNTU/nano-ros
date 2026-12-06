---
guideline: 169
title: An RMW backend's steady-state allocation is declared with a reason
category: B
status: active
source: []
gate:
- rmw-alloc-sites
nets: []
incidents:
- 777
since: 2026-12
---

# GL-0169 — An RMW backend's steady-state allocation is declared with a reason

## Rule

An allocation an RMW backend makes on its steady-state path (publish, take,
request, reply) is declared in `scripts/rmw-alloc-sites.py`'s `DECLARED`
table with its reason. An undeclared one fails the gate, so a new per-message
allocation is argued for rather than merged.

## Why

Seven ABI deviations were justified by "pools are baked", a claim true of one
backend in five. The conclusion held; the reason did not, and a reason nobody
can re-run can be wrong for years (issue 0777). A per-message allocation
decides whether an image may reason about worst-case latency and heap
exhaustion as if the heap were frozen after setup.

## How to apply

- Allocation at entity creation is expected: every backend is `core+alloc`.
  The rule is about the data plane only.
- XRCE and uORB do not allocate after setup; cyclonedds and zenoh do, and so
  does the cffi lending fallback. A change that moves a backend between those
  groups says so.
- An entity-creation allocation with an error return is fallible (GL-0137).
