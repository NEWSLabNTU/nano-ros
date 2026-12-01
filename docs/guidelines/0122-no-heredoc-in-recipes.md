---
guideline: 122
title: No heredoc in a `just` recipe or a YAML `run:` block
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0122 — No heredoc in a `just` recipe or a YAML `run:` block

## Rule

Inside a `just` recipe or a YAML `run:` block, write multi-line text with
`printf`, one argument per line and the indentation inside the quotes, never a
heredoc.

## Why

A column-0 line there is parsed as syntax: a heredoc terminator must be at
column 0, and `just`'s body dedent fights any `sed` strip added to compensate.
It cost four failures in one day, each with an error naming something else.
