"""Did a `just ci <lane>` run reach its CELLS, or die in its preflight? — issue 1754.

A staged lane's cells step is ONE workflow step (`just ci matrix`,
`just ci matrix-nightly`, `just ci tier1 run`), and inside it
`scripts/ci/run-lane-steps.sh` runs several recipes in order — `check::default`
first, the cells (`test-all`, …) after. So the step's outcome cannot say which
of them failed: run 37685900447 died in `check fast`'s
`zephyr-workspace-foreign-checkout` gate 2m13s in, ran 0 cells, and the stage
reporter printed `VERDICT: cells ran and FAILED`.

The runner already prints a POSITIVE marker per inner step, and those are what
this reads — never the absence of `PASS` lines:

    ==> ci tier2 [1/4] check::default — started 21:51:44Z
    <== ci tier2 [1/4] check::default — FAILED after 2m13s (at 21:53:57Z)

One parser for every reader: `lane-stage.py --report` (the in-workflow half,
over the file `NROS_LANE_STEP_RECORD` names, which the runner appends the same
lines to), `lane-stage.py --history` and `nightly-triage.py` (over the job log).
The runner's format and this parser are one contract, and `lane-stage.py
--selftest` runs the real runner against a stub `just` to hold it.

#5258: a cell STEP starting is not a cell running. `test-all` has
preconditions of its own (`_require-fixtures-ready`), and when they failed in
0 s the reporter said `VERDICT: cells ran and FAILED` with no cell run
(run 46824423191). The runner now tags each start line `(cells marked)`, and
a cell step prints, once its preconditions pass:

    === ci tier2 [3/6] test-all — cells started 06:51:07Z

Under a tagged start, ONLY that line counts as cells having run: a cell step
that FAILED without it stopped in its own preflight. An untagged start (a log
from before #5258) keeps the old reading, a cell step that started ran cells.
"""

import collections
import re

# The inner recipes whose running IS the cells — the runtime verdict a staged
# lane exists to produce. Everything else a lane's `steps=(…)` names
# (`check::default`, `rust-rtos-link-check`, `check::weak-symbols-image`) is a
# gate or a build: its failure BEFORE a cell starts means no cell ran.
# AUTHORED; `lane-stage.py --selftest` checks the tier-2 lane's array in
# `just/ci.just` still starts with a non-cell and contains a cell.
CELL_STEPS = frozenset({"test-all", "test-ignored", "zephyr::tier3-cell"})

# `re.search`, not `match`: a GitHub job log prefixes every line with the job
# name, the step and a timestamp.
_START = re.compile(r"==> ci (\S+) \[(\d+)/(\d+)\] (\S+) — started(.*)$")
_CELLS = re.compile(r"=== ci (\S+) \[(\d+)/(\d+)\] (\S+) — cells started")
_END = re.compile(r"<== ci (\S+) \[(\d+)/(\d+)\] (\S+) — (ok|FAILED) after")
# GitHub #7551: a lane recipe can refuse BEFORE the step runner starts. In
# `just ci matrix`, `_matrix-run` runs `_lane-gate` (the fixture-freshness gate)
# ahead of `run-lane-steps.sh`, so a refusal there left no runner marker at all,
# and the reporter read the failed cells step as `cells ran and FAILED`.
# `scripts/ci/lane-refused.sh` prints this line for such a refusal:
#     <== ci tier2 _lane-gate — refused before the cells (06:51:07Z)
# It counts as a FAILED step that is not a cell.
_REFUSED = re.compile(r"<== ci (\S+) (\S+) — refused before the cells")

Reached = collections.namedtuple("Reached", "cells_ran failed_step started")


def reached_cells(text):
    """Read the runner's markers out of `text`.

    `cells_ran` is
      True   a CELL step printed `cells started` (#5258), or, in a log whose
             start lines are untagged, a CELL step started;
      False  a step reported FAILED and no cell started — a non-cell
             preflight, or a cell step's OWN preconditions — positively,
      None   no runner markers, or a non-cell step started and never ended
             (a killed or truncated log): nobody said, so callers keep the
             step-outcome classification.
    `failed_step` is the first inner step that reported FAILED, or "".
    """
    started, failed, cells = [], [], False
    for line in (text or "").splitlines():
        m = _START.search(line)
        if m:
            step = m.group(4)
            started.append(step)
            if step in CELL_STEPS and "(cells marked)" not in m.group(5):
                cells = True  # an older runner: the start is the evidence
            continue
        if _CELLS.search(line):
            cells = True
            continue
        m = _END.search(line)
        if m and m.group(5) == "FAILED":
            failed.append(m.group(4))
            continue
        m = _REFUSED.search(line)
        if m:
            failed.append(m.group(2))
    first_failed = failed[0] if failed else ""
    if cells:
        return Reached(True, first_failed, started)
    if failed:
        return Reached(False, first_failed, started)
    # A cell step that started and never ended or said its cells began is a
    # killed or truncated log: nobody said.
    return Reached(None, first_failed, started)


# A MEASUREMENT step still runs after an earlier step went red (the 2968
# stale-row PR found that run-matrix 48001059811 and 48068636267 both stopped
# at a red `test-all`, so `check::max-frame` never reported, and the frame
# data was missing exactly when it was wanted). The property lives on the
# recipe, `[metadata("lane-step", "measurement", "<why>")]`, so every lane
# that names the step gets it and no `steps=(…)` array changes spelling.
MEASUREMENT = ("lane-step", "measurement")


def _recipe(dump, step):
    """The recipe `step` (`a::b::c`) in a `just --dump-format json` dump."""
    *mods, name = step.split("::")
    node = dump
    for m in mods:
        node = (node.get("modules") or {}).get(m)
        if node is None:
            return None
    return (node.get("recipes") or {}).get(name)


def measurement_steps(dump, steps):
    """The `steps` whose recipe carries `[metadata("lane-step", "measurement", …)]`."""
    out = []
    for step in steps:
        recipe = _recipe(dump, step) or {}
        for attr in recipe.get("attributes") or []:
            md = attr.get("metadata") if isinstance(attr, dict) else None
            if md and tuple(md[:2]) == MEASUREMENT:
                out.append(step)
                break
    return out


if __name__ == "__main__":
    # `just --dump --dump-format json | lane_step_markers.py measurement <step>…`
    # prints the measurement steps, one per line; an unreadable dump is exit 1,
    # which the runner reports and treats as "none".
    import json
    import sys

    if len(sys.argv) < 2 or sys.argv[1] != "measurement":
        sys.exit("usage: lane_step_markers.py measurement <step>... < just-dump.json")
    try:
        _dump = json.load(sys.stdin)
    except ValueError as e:
        sys.exit(f"lane_step_markers: unreadable `just --dump` ({e})")
    for _s in measurement_steps(_dump, sys.argv[2:]):
        print(_s)
