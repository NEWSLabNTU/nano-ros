---
guideline: 102
title: Prove a replacement is a superset before force-pushing a patch line
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0102 — Prove a replacement is a superset before force-pushing a patch line

## Rule

Before force-pushing a patch branch, anchor the old ref (push it to a
branch), then prove the new tree is a superset of the old: no file of the old
tree missing from the new, and each old patch's content present.

## Why

"The commits look similar" is not proof, and a force-push without the old
ref is irreversible.

## How to apply

This is a maintainer-only operation on a vendored fork's patch line (GL-0099).
It is not about pull-request branches, and an agent never force-pushes a fork
(GL-0156).
