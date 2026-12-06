---
guideline: 64
title: Activate the environment after cloning, entering a worktree or switching branch
category: F
status: active
source: []
gate:
- activate-shells
nets: []
incidents:
- 466
since: 2026-12
---

# GL-0064 — Activate the environment after cloning, entering a worktree or switching branch

## Rule

After cloning, run one of `direnv allow`, `source ./activate.sh` or `source
./activate.fish` before building. After entering a worktree or switching
branch, re-source it from that checkout and run `just setup-cli`. The activate
files are the source of the environment and PATH.

## Why

Without them `zpico-sys/build.rs` panics with `FREERTOS_PORT not set`, and
the in-tree CLI is not on PATH. After a switch, the CLI's source stamp is what
fixtures key on (issue 0466), and a stale in-tree CLI fails the census step of
every ninja run.

## How to apply

An inherited absolute path into another checkout is GL-0126's concern, not
this one's: re-sourcing does not replace re-rooting.

Absorbs GL-0088 (retired).
