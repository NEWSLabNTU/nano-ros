---
guideline: 91
title: In agent shells, guard globs and split lists explicitly
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0091 — In agent shells, guard globs and split lists explicitly

## Rule

In zsh agent shells, don't rely on an unmatched glob or on unquoted word
splitting: use `find` for patterns that may not match, and arrays or `xargs` for
lists.

## Why

An unmatched glob aborts the whole compound command (`rm -rf foo* &&
build` never builds), and unquoted `$var` does not word-split, so a loop over
`$FILES` sees one argument.
