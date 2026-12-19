---
guideline: 1
title: A gate names the rule it enforces, and a rule names its gate
category: K
legacy: []
status: active
source:
- rfc-0147
gate:
- guideline-schema
- guideline-gate-links
nets: []
incidents: []
since: 2026-12
---

# GL-0001 — A gate names the rule it enforces, and a rule names its gate

## Rule

Every guideline names the gate that enforces it, or says `convention`
when none does. Every `just check` recipe names the guideline it enforces in a
`[metadata("guideline", "GL-NNNN")]` attribute, or says
`[metadata("guideline", "none", "<reason>")]` for plumbing. The two names agree.

## Why

A rule whose gate was deleted still reads as enforced, and a gate whose
rule was retired survives with no purpose. Neither shows up from one side;
naming both ends makes the pair checkable.

## How to apply

The schema half is enforced now (`guideline-schema`: every name in `gate:`
is a real check recipe or `test:` file). The recipe-to-rule half is phase-594
W6 (`guideline-gate-links`, with a shrinking baseline of recipes not yet
linked).
