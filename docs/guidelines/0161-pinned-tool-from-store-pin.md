---
guideline: 161
title: A recipe runs a pinned tool's store copy, never whatever PATH holds
category: F
status: active
source:
- rfc-0103
gate: convention
nets:
- "git grep -nE 'command -v (sccache|ninja|cmake|qemu-system)' -- justfile just scripts"
incidents:
- 3133
since: 2026-12
---

# GL-0161 — A recipe runs a pinned tool's store copy, never whatever PATH holds

## Rule

A recipe resolves a tool the index pins from its store pin, the way
`scripts/lib/sdk-pin.sh` reads it, not from PATH. A host install on PATH is
used only when no pinned copy exists, and a store copy off this checkout's pin
is never used. When an accelerator (a compiler cache, a linker) is absent, the
lane says so in its output; it never runs silently without it.

## Why

A full `just ci gate` ran to the end with no sccache: the justfile asked
`command -v sccache`, and only `activate.sh` puts the pinned copy on PATH, so
a shell that never sourced it compiled everything uncached and nothing said so
(issue 3133). Every timing taken in that state was void, and nothing in the
log told anyone.

## How to apply

- How a store path is built is GL-0138: constructed from the pin, never found
  by listing the store.
- A recipe must work without `activate.sh` (RFC-0103 D6), so "it is on PATH
  after activation" is not resolution.
- An image that bakes a tool on PATH (the CI base image) is the fallback case,
  and stays valid.
- Reporting the missing accelerator is GL-0052's rule applied to speed: the
  step does not fail, but it does not stay quiet either.
