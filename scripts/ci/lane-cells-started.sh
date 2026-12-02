#!/usr/bin/env bash
# #5258 — a cell step says, positively, that its cells STARTED.
#
# `scripts/ci/run-lane-steps.sh` marks each inner step's start and end, and
# `scripts/lib/lane_step_markers.py` read a cell step that STARTED as cells
# that ran. A cell step has preconditions of its own (`test-all` needs
# `_require-fixtures-ready`), so when they failed in 0 s the reporter printed
# `VERDICT: cells ran and FAILED` with no cell run (run 46824423191). A cell
# step now runs this once its preconditions have passed, and only this line
# counts as cells having run.
#
# Outside the runner (no NROS_LANE_STEP_TAG) it prints nothing: a developer's
# `just test-all` is not a lane.
set -uo pipefail
[ -n "${NROS_LANE_STEP_TAG:-}" ] || exit 0
line="$(printf '=== %s — cells started %s' "$NROS_LANE_STEP_TAG" "$(date -u '+%H:%M:%SZ')")"
printf '%s\n' "$line"
if [ -n "${NROS_LANE_STEP_RECORD:-}" ]; then
    printf '%s\n' "$line" >> "$NROS_LANE_STEP_RECORD" || true
fi
