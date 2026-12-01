---
guideline: 15
title: The C and C++ user API is a thin wrapper over Rust
category: C
legacy:
- C1
status: active
source:
- rfc-0019
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0015 — The C and C++ user API is a thin wrapper over Rust

## Rule

The public C and C++ API forwards to the Rust core and only adapts types
and ergonomics. It holds no business logic, state machine or behaviour the
core already has.

## Why

Logic in the C/C++ layer is a second implementation that drifts from the
core's.

## How to apply

The per-change checklist is RFC-0019. Mirrored registration fields (name,
type, QoS, callback, handle id, written once) are accepted there; lifecycle
state is not.

Method (from RFC-0020, the phase-83 audit): scope `packages/api/nros-c/src/`
and `packages/api/nros-cpp/src/` plus their headers, and list every site as
`path:line`, one sentence and a severity (blocker / warn / nit), grouped by
crate, for five classes:

1. a reimplemented state machine (goal lifecycle, request/reply tracking);
2. a retry, timeout or polling loop spinning an executor of its own;
3. CDR framing outside `nros-serdes` / `nros::cdr`;
4. key-expression or topic construction outside `TopicInfo` /
   `ServiceInfo` / `ActionInfo`;
5. a direct transport call (`zpico_*`, `uxr_*`) instead of `Session` /
   `Publisher`.

A blocker becomes an issue; warn and nit are filed or fixed in passing, one
finding per commit. Phase-83's findings are in archived RFC-0020.
