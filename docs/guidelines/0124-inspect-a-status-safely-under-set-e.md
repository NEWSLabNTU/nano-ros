---
guideline: 124
title: Capture a command's status so `set -e` cannot swallow it
category: L
status: active
source: []
gate:
- set-e-bare-assignment
- workflow-indexed-apt
nets: []
incidents:
- 1249
- 1466
since: 2026-12
---

# GL-0124 — Capture a command's status so `set -e` cannot swallow it

## Rule

Under `set -e`, capture a status you mean to inspect with `rc=0;
out="$(cmd)" || rc=$?` or `if out="$(cmd)"; then`, and a list a command
produces with `if ! pkgs="$(…)"; then … exit 1; fi`, never as a bare `$(…)` in
argument position.

## Why

`out="$(cmd)"` then `rc=$?` never reaches the handler (issue 1249). A
`$(…)` argument discards the producer's status: `apt-get install -y $(…)` went
green over a traceback and a whole lane ran without clang (issue 1466).
