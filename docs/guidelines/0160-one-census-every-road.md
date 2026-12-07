---
guideline: 160
title: Every image is censused through the one census, whatever its language or road
category: C
status: active
source:
- rfc-0100
- rfc-0103
gate: convention
nets:
- "git grep -nE 'NROS_DECLARED_[A-Z_]+' -- cmake packages zephyr ':!*/generated/*'"
- "git grep -nE 'write_for_(leaf|model)|sizing-descriptor' -- packages/cli"
incidents:
- 1378
- 1407
since: 2026-12
---

# GL-0160 — Every image is censused through the one census, whatever its language or road

## Rule

What an image declares (nodes, endpoints, parameters, QoS, pools) is counted
once, by the one census, and handed to every consumer as the sizing
descriptor. Rust, C and C++ packages, and the cargo, cmake and west roads,
reach the same producer and the same composer; none counts for itself or
carries a count through its own knob. A road that cannot state a fact refuses
it with the missing input's reason. It never substitutes a default or skips
the census.

## Why

Each road that counted for itself drifted. A model road stated one node for an
image registering three (issue 1407), and a standalone leaf failed on a budget
it never received (issue 1378). On 2026-12-05 one road stopped passing the
descriptor to the census host, so its parameter store fell back to 32 slots
and refused real declarations (fixed by PR #5569). Nothing failed at build
time; a downstream CI run caught it.

## How to apply

- A new language, road or package shape is wired to the existing producer
  (`nros_sizing_descriptor`, RFC-0100 D4) before it ships, never to a parallel
  counter.
- A consumer reads the descriptor through `nros-sizing-descriptor` and uses
  only `Fact::stated()`. A refused field keeps its worst case and says so.
- A capacity floor belongs to the consumer that names the pool (GL-0141), not
  to the census.
- The `NROS_DECLARED_*` carriers that remain are on the roads RFC-0100 lists as
  having no producer, each named there with its issue. A new one needs the
  same.
- Proposed gate: `census-road-coverage` ([issue 3150](../issues/3150-census-road-coverage-gate.md)).
  For every road in `scripts/nros-build-wiring.py`'s map, one image per
  language must produce a descriptor that states the counts the image
  declares, or refuses them naming an issue. A road with no producer and no
  named refusal fails. The issue lists the current state per road and the
  fixture rows that can serve as images.
