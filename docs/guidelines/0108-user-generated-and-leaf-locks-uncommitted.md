---
guideline: 108
title: User-side `generated/` trees and leaf locks are never committed
category: C
status: active
source:
- rfc-0104
gate:
- cargo-registry-pins
- leaf-lockfiles
nets: []
incidents: []
since: 2026-12
---

# GL-0108 — User-side `generated/` trees and leaf locks are never committed

## Rule

`generated/` in examples, fixtures and tests is never committed, and
neither is a leaf's `Cargo.lock`: a lock is tracked exactly when its directory
is in the index's `[rust] locked_roots`. When a lock and a missing `generated/`
collide, delete the lock.

## Why

Those trees come from the user's own message packages and do not exist in
a fresh clone; a committed lock beside one names crates nobody has (it made the
fixture build unrunnable on a fresh host).

## How to apply

`packages/interfaces/*` are the exception: core pre-generated packages,
committed with their locks. Every other leaf's lock is seeded from
`locks/cargo-registry.lock` on its first build.
