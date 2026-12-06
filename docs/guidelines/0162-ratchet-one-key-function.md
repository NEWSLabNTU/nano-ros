---
guideline: 162
title: A ratchet writes and compares its baseline through one key function
category: K
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0162 — A ratchet writes and compares its baseline through one key function

## Rule

A gate that compares measurements with a stored baseline builds the key of a
stored row and the key of a measured item with the same function. Its
self-test round-trips: write a baseline from a measurement, read it back, and
require every measured item to match its own row.

## Why

`check-max-frame` keyed stored rows one way and measured symbols another. The
two drifted apart (an old trailing back-reference, and const arguments not
erased to a family), so 31 frames that had not grown read as "(new)", and the
gate went red on unchanged code while one real regression hid among them
(issue 3134, filed by PR #5577).

## How to apply

- A key change re-keys the stored rows in the same commit, at their existing
  values, so the diff shows no value moving.
- A round-trip self-test is cheap: it needs no build, only a measurement
  fixture. Run it on every invocation.
