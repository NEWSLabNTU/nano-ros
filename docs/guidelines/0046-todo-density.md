---
guideline: 46
title: TODO, FIXME and HACK markers name their issue
category: G
legacy:
- G3
status: active
source: []
gate: convention
nets:
- git grep -nE 'TODO|FIXME|HACK|XXX' -- 'packages/*.rs' 'packages/*.c' 'packages/*.cpp' 'packages/*.h' 'packages/*.hpp' ':!*/generated/*'
incidents: []
since: 2026-12
---

# GL-0046 — TODO, FIXME and HACK markers name their issue

## Rule

A TODO, FIXME, HACK or XXX in source names the issue that tracks it, and
the open-issue backlog is triaged.

## Why

Untracked markers accumulate and outlive everyone who knew what they
meant.
