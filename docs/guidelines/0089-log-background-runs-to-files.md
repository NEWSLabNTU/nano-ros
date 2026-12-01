---
guideline: 89
title: Write a background run's full log to a file
category: L
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0089 — Write a background run's full log to a file

## Rule

A background build or test writes its full log to a file, which is read
afterwards; its output is not piped through `tail`.

## Why

`cmd | tail -N` swallows the mid-log error that explains the failure.
