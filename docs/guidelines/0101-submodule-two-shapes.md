---
guideline: 101
title: A submodule pins an untouched release or tracks our fork's patch branch
category: G
status: active
source: []
gate:
- fork-deltas
- third-party-is-submodules
- submodule-pinned-locks
nets: []
incidents:
- 409
since: 2026-12
---

# GL-0101 — A submodule pins an untouched release or tracks our fork's patch branch

## Rule

A submodule either pins a stable release of an untouched upstream, or tracks
a patch branch on our fork, recorded in `.gitmodules` (`branch =`). The fork's
`main` mirrors upstream; patches never land on it. Create the fork and branch
before the first patch.

## Why

With patches on `main`, "what have we changed?" stops having an answer:
zenoh-pico's `main` was once a four-commit orphan while the real branch sat four
months stale.

## How to apply

A repository we author (`play_launch`, `px4-rs`) has no upstream, so its
`main` is the line, and its pin tracks its latest `main`: a lag there is just
a lag. After advancing `play_launch`, run `just setup-launch-resolve` and `just
check submodule-pinned-locks` (issue 0409).

Resolve a pin's branch by containment (`git merge-base
--is-ancestor <pin> <branch>`), not by matching branch heads.
