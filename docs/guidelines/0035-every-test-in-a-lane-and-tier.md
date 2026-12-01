---
guideline: 35
title: Every test belongs to a lane, and every lane to a tier
category: E
legacy:
- E10
status: active
source:
- rfc-0061
gate:
- required-features-reachable
- tier-has-ci-owner
- skippable-tests-tolerant
nets: []
incidents:
- 1314
since: 2026-12
---

# GL-0035 — Every test belongs to a lane, and every lane to a tier

## Rule

Every test is run by at least one lane of a declared tier (RFC-0061),
and its scope says where, by coordinates or a capability the lane claims,
never by what this host happens to have.

## Why

Cargo skips a `required-features` target silently, and issue 1314's
target was in no lane at all, reading as a flake for weeks.

## How to apply

For each test file added since the baseline, name the lane and tier that
runs it; "none" is the finding.
