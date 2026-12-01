---
guideline: 47
title: Docs name the command that answers, not a version or a count
category: H
legacy:
- H1
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0047 — Docs name the command that answers, not a version or a count

## Rule

A doc does not state a version or a count that changes; it names the
command that answers. Contributor docs (CLAUDE.md, AGENTS.md, the guidelines)
describe the project as it is.

## Why

Stated versions and counts drift (CLAUDE.md stopped stating the
`ros-launch-manifest` tag after it drifted twice).

## How to apply

An index entry or a guideline citing a path, phase or gate that moved is a
finding.
