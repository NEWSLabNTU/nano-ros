---
guideline: 107
title: Message crates are path dependencies, never registry names
category: C
status: active
source:
- rfc-0067
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0107 — Message crates are path dependencies, never registry names

## Rule

A leaf manifest depends on a message crate by path, at version `0.0.0`,
never by a registry name (`std_msgs = "*"`). A core pre-generated message
package is path-depended with no version at all.

## Why

A bare name resolves against the public crates.io, and pinning either
spelling broke root-workspace resolution twice.
