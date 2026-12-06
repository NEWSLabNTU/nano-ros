---
guideline: 123
title: Don't commit a generated file every pull request touches
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 883
- 884
since: 2026-12
---

# GL-0123 — Don't commit a generated file every pull request touches

## Rule

A file that every pull request would regenerate is not committed: it is
generated where it is read, and gitignored.

## Why

One shared committed file serializes the merge queue: one merge ejects
every other entry (issues 0883/0884). A merge driver cannot fix it, because
GitHub rebases queue entries server-side, where `.gitattributes` drivers do not
run.

## How to apply

The issue list was the case that taught it. Since the migration it is not a
file on any pull request's branch: issues are GitHub issues, and `just
issues` reads a mirror that CI writes to its own `issues-mirror` branch, which
no pull request touches (RFC-0149 D3).
