---
id: 3063
title: "`check stack-floor-compiler-cache` asked PATH for sccache, so a shell without activate.sh turned its skip into a red that blocked a push"
status: resolved
type: bug
severity: medium
area: [ci, build, testing]
found: 2026-12-01
related: [issue-3058, issue-1758]
---

## What happened

The fast gate `stack-floor-compiler-cache` (issue 3058) looked for sccache with
`command -v sccache` and called `nros_check_skip` when it found none. On
newslab-118, in a shell that had not sourced `activate.sh`, the store's
sccache (`~/.nros/sdk/sccache/<pin>/bin`) was not on PATH, so the gate skipped.
Under the nextest gate harness a skip is never a pass (issue 1758): it reported
`[UNMET PRECONDITION]` and the pre-push `check fast` refused the push.

Two defects, one per half of issue 1758's rule:

1. **Scope.** sccache is opt-in (`[tool.sccache] need = "opt-in"`), so whether
   a run can attempt this gate is a property of its lane. The recipe declared
   only `needs:cmake` and `needs:cc`, so every lane claimed it, including a
   developer worktree whose setup never installs sccache.
2. **Resolution.** It asked PATH, which depends on the shell. The pinned tool
   has one answer independent of the shell: `index_tool.py resolve`.

## Fix

- A capability `sccache` in `.config/gate-lanes.toml`, probed by
  `gate-lane-preflight.py` through `index_tool.py resolve sccache sccache` (the
  store's copy, else a PATH copy passing the pin's smoke), with the remedy
  `nros setup --tool sccache`.
- The `fast` and `build` lanes claim it: the ci-base image bakes the pinned
  sccache under `/usr/local/bin`. `dev` and `ci` do not, so on a worktree the
  gate is listed as not run rather than failing. It still runs by name.
- The recipe declares `[group('needs:sccache')]`, resolves the binary through
  the index and passes it to the test as `NROS_TEST_SCCACHE`. The test script
  resolves it the same way when run directly.

## Verified

With every `.cargo/bin` and `.nros` entry stripped from PATH and no
`activate.sh`, `command -v sccache` finds nothing (the old recipe's skip), and
`just check stack-floor-compiler-cache` now passes 6 of 6. With
`NROS_HOME=/nonexistent`, `gate-lane-preflight.py fast` refuses with
"sccache: the pinned sccache is not installed, fix: nros setup --tool sccache".
