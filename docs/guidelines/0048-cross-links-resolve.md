---
guideline: 48
title: RFC, issue and phase links resolve
category: H
legacy:
- H2
status: active
source: []
gate:
- markdown-links
nets: []
incidents:
- 3144
since: 2026-12
---

# GL-0048 — RFC, issue and phase links resolve

## Rule

Links between RFCs, issues and phases resolve, no doc is orphaned, and an
item marked archived is in `archived/`. A repo path written in backticks in a
current doc names a file that exists.

## Why

A dead cross-link hides the record a reader was sent to find. A backticked
path to a moved file does the same, and a link check that reads only
`[text](path)` cannot see it.

## How to apply

- `check-markdown-links` reads both. The backticked-path pass skips
  placeholders, gitignored paths and dated records (an `archived/` path, a
  date in the file name, the changelog).
- Paths still dead are counted per file in
  `.config/backticked-path-baseline.txt`. The count only goes down: fix a
  path, then rewrite the baseline with `--write-path-baseline`.
- A doc that names a file because it is gone says so in the sentence.
