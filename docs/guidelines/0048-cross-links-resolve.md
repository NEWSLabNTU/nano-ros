---
guideline: 48
title: RFC, phase and issue references resolve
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

# GL-0048 — RFC, phase and issue references resolve

## Rule

Links between RFCs and phases resolve, no doc is orphaned, and an item
marked archived is in `archived/`. An issue is referenced as GitHub `#N`; a
link to a frozen `docs/issues/` file still resolves. A repo path written in
backticks in a current doc names a file that exists.

## Why

A dead cross-link hides the record a reader was sent to find. A backticked
path to a moved file does the same, and a link check that reads only
`[text](path)` cannot see it.

## How to apply

- Issues moved to GitHub with the migration (RFC-0149 D3), so a new reference
  names the GitHub number, never a new `docs/issues/` path. The frozen files
  stay where they are, so existing links keep resolving.
- `check-markdown-links` reads both. The backticked-path pass skips
  placeholders, gitignored paths and dated records (an `archived/` path, a
  date in the file name, the changelog).
- Paths still dead are counted per file in
  `.config/backticked-path-baseline.txt`. The count only goes down: fix a
  path, then rewrite the baseline with `--write-path-baseline`.
- A doc that names a file because it is gone says so in the sentence.
