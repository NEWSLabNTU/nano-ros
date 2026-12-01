---
guideline: 129
title: A missing dependency on a self-hosted runner is fixed in its image
category: L
status: active
source: []
gate: convention
nets: []
incidents:
- 1457
- 1482
since: 2026-12
---

# GL-0129 — A missing dependency on a self-hosted runner is fixed in its image

## Rule

A dependency missing on a self-hosted runner is added through the index,
which generates the runner image's Dockerfile, never by a host `apt install`.

## Why

The runner is a non-root container with all capabilities dropped, so the
generated image is the only producer of a system package (issues 1457/1482).

## How to apply

The loop is `runner-container.sh --build/--run`, then `runner-doctor.sh`;
docs/development/multi-agent-ci-workflow.md has it.
