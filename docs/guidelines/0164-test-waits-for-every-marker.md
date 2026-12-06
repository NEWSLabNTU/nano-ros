---
guideline: 164
title: A test waits for every marker it asserts, in any order, before it stops the guest
category: E
status: active
source: []
gate: convention
nets: []
incidents:
- 3135
- 636
since: 2026-12
---

# GL-0164 — A test waits for every marker it asserts, in any order, before it stops the guest

## Rule

A test that asserts several output markers waits for all of them, in any
order, before it stops the emulator or process (`QemuProcess::wait_for_output_each`).
It never waits for one marker and assumes another has already been printed.

## Why

The Zephyr Cortex-M pub/sub cells waited for one of two lines, killed QEMU,
then asserted both. Zephyr flushes its log on its own thread, so the order of
the two lines is not fixed, and the cell failed when the other line came
second (issue 3135). Each language had documented a different "reliable"
order, which is the sign that neither was a property of the image.

## How to apply

The markers are `nros_tests::output` constants (GL-0031). One wait with one
budget covers all of them.
