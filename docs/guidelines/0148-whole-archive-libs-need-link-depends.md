---
guideline: 148
title: A library linked through a raw `-Wl,` flag gets `LINK_DEPENDS`
category: A
status: active
source: []
gate: convention
nets: []
incidents:
- 475
since: 2026-12
---

# GL-0148 — A library linked through a raw `-Wl,` flag gets `LINK_DEPENDS`

## Rule

A library reached through a raw `-Wl,...` link flag is named in the
consumer's `LINK_DEPENDS`, never also in `target_link_libraries()`.

## Why

CMake cannot see a file inside a flag, and `add_dependencies()` adds only
order, so a backend edit left every C/C++ example holding old code (issue 0475).
Linking the archive again reorders ld's single pass and breaks the whole-archive
group.

## How to apply

Verify with `ninja -C <dir> -t query <exe>`: the `.a` appears under `|`,
and touching a backend source relinks.
