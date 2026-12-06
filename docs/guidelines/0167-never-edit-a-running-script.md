---
guideline: 167
title: Never edit a script while it runs
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0167 — Never edit a script while it runs

## Rule

Never edit a shell script, justfile recipe or gate script in place while a run
of it is in progress. Wait for the run to finish, or edit a copy in another
checkout.

## Why

bash reads a script as it executes, by offset. An edit that shifts the bytes
under a running script makes it resume mid-line, running a fragment of the
new text or skipping a step, and the failure looks like a bug in the script
rather than in the edit.

## How to apply

A long gate runs from its own worktree, so the checkout you edit is never the
one it reads. Check for a running gate before switching branch in a shared
checkout: a branch switch rewrites the scripts too.
