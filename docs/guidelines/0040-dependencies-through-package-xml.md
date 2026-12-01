---
guideline: 40
title: Dependencies are declared in `package.xml` and resolved through one list
category: F
legacy:
- F4
status: active
source:
- rfc-0062
- rfc-0067
gate:
- prereq-roles
- rosdep-snapshot
- dist-runtime-deps
- workflow-indexed-apt
- sysdep-remedies
nets:
- git grep -nE '(apt(-get)?|dnf|brew|pip3?) install' -- '*.md' 'just/*' 'scripts/*' ':!docs/issues/**' ':!docs/roadmap/**' ':!CHANGELOG.md'
incidents: []
since: 2026-12
---

# GL-0040 — Dependencies are declared in `package.xml` and resolved through one list

## Rule

A package states what it needs as `package.xml` keys. Every key resolves
through the index's `[prereq.*]` (one namespace over four providers, rosdep
names kept, an unknown key an error), and `nros setup` obtains it. No second
list states a tool or system package.

## Why

A README's `apt install`, a script installing a package or a workflow's
hand-written apt line is a second list that drifts from the index.

## How to apply

Flag a second list, a duplicate (one package under two keys, or a message
package declared in `package.xml` and again as a manifest dependency, which
`nros configure` writes per RFC-0067), a need `nros setup` does not meet, and
an undeclared runtime dependency of a prebuilt dist.
