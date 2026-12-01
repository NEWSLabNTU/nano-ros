---
guideline: 37
title: Errors say what and how to fix; contracts are enforced
category: F
legacy:
- F1
status: active
source: []
gate: convention
nets: []
incidents:
- 54
since: 2026-12
---

# GL-0037 — Errors say what and how to fix; contracts are enforced

## Rule

An `nros` failure says what went wrong and how to fix it, and a contract
the code declares is checked against its consumer, never assumed.

## Why

Declared-but-unverified contracts drift deep before anyone notices (the
board zephyr-line check, issue 0054).

## How to apply

Hunt for "declares X but never checks the consumer matches X".
