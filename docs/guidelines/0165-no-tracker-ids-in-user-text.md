---
guideline: 165
title: An internal tracker id never reaches user-facing text
category: F
status: active
source: []
gate:
- user-text-issue-ids
nets: []
incidents:
- 2270
since: 2026-12
---

# GL-0165 — An internal tracker id never reaches user-facing text

## Rule

Text a user reads (a CLI message, a build script's output, the book) never
carries an internal tracker id such as `(issue 1572)`. The id stays in a
comment beside the string; a comment written into a generated file keeps its
id too.

## Why

A newcomer's first build printed `(issue 1572)` and `(issue 1352)`. They read
as "known bug" and lead nowhere from a terminal (issue 2270).

## How to apply

`user-text-issue-ids` reads Rust string literals in the CLI and every build
script. Say what to do instead: name the command, the setting or the file.
