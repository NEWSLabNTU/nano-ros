---
id: 3132
title: "`zephyr-python-floor` is a units gate whose lister ignores list mode, so its result lines become test names and can stop the next `check fast` from starting"
status: open
type: bug
severity: medium
area: [ci, gates]
related: [phase-543, 2821]
found: 2026-12-06
---
## Seen

A `just check fast` on a heavily loaded host (newslab-142, load1 about 700 on
80 CPUs) was followed by a second `just check fast` in the same worktree that
ran no gate at all:

```
error: for config file `build/gates/nextest-gates.toml` provided by tool `nros-gates`, failed to parse profile.default.overrides at index 634
  error: unexpected comma
 1 │ test(=fast::check::zephyr-python-floor#zephyr-python-floor: 6 passed, 0 failed)
gate-nextest nextest-gates: build or setup failed (nextest exit 96), not a test result
```

The generated config held seven such overrides, one per line the gate's test
script prints (`fast::check::zephyr-python-floor#  ok    NROS_PYTHON wins`, …).
The run after that (the junit had been removed by the failed run) started
normally.

## Cause

Two defects, the second making the first fatal.

1. `zephyr-python-floor` (`just/check/workflows.just`) carries
   `[group('units')]`, so `check-gate-lists.py`'s `gate_units` runs it with
   `NROS_GATE_LIST_UNITS=1` and takes every stdout line as a unit name. Its
   recipe, `bash tests/zephyr-python-floor-tests.sh`, does not read that
   variable: it runs the tests and prints their results. Measured:

   ```
   $ NROS_GATE_LIST_UNITS=1 just check zephyr-python-floor
     ok    floor read from python.cmake
     …
   zephyr-python-floor: 6 passed, 0 failed
   ```

   So the gate is seven "units" named after its own output, each of which runs
   the whole script again. The other five units gates (`linux-check`,
   `scaffold-builds`, `sched-dim-arms`, `template-copy-out`,
   `zephyr-sync-workspace-manifest`) list proper unit names; swept with
   `NROS_GATE_LIST_UNITS=1 just check <gate>` over every
   `[group('units')]` recipe.

2. `nextest_config` in `scripts/check/check-gate-lists.py` writes a
   `priority` override for every junit test name of the previous run that took
   10 s or more, as `filter = 'test(=<name>)'`, and skips only names holding a
   `'`. A name holding a comma (or anything else nextest's filter grammar
   reads) produces a config nextest refuses to load, and the whole lane stops
   before running anything. A unit of this gate takes under 1 s on a quiet
   host, so the priority row is normally never written, which is why this
   stayed hidden: it needs a run slow enough to push a unit past 10 s.

## Fix

- Give `tests/zephyr-python-floor-tests.sh` a list mode that prints its case
  names (one per line, no spaces) under `NROS_GATE_LIST_UNITS=1`, and run one
  case under `NROS_GATE_UNIT`, as the other units gates do; or drop
  `[group('units')]` from the recipe.
- In `nextest_config`, match a junit name the way the attribute overrides
  already do (an anchored regex with the name escaped), or skip any name that
  is not a well-formed gate test name, so one bad name can never stop a lane.
- A `check-gate-lists.py` self-test case: a unit lister that prints a line
  with a space or comma is refused at listing time, naming the gate.
