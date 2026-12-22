#!/usr/bin/env bash
# GitHub #7551 — a lane recipe says, positively, that it refused BEFORE its
# step runner started.
#
#   scripts/ci/lane-refused.sh <lane> <step>
#
# `just ci matrix` runs its own gates (`_lane-gate`, the fixture-freshness
# check) ahead of `scripts/ci/run-lane-steps.sh`, so a refusal there wrote no
# runner marker, and `lane-stage.py --report` read the failed cells step as
# `VERDICT: cells ran and FAILED` (run 51072657162: five fixtures missing, no
# cell started). This prints one line that `scripts/lib/lane_step_markers.py`
# reads as a failed non-cell step, and appends it to `$NROS_LANE_STEP_RECORD`
# like the runner's own markers. `lane-stage.py --selftest` runs this script and
# parses its output, so the emitter and the parser cannot drift apart.
#
# It only reports: it exits 0, and the caller keeps its own failing status.
set -uo pipefail
[ "$#" -eq 2 ] || { echo "usage: lane-refused.sh <lane> <step>" >&2; exit 0; }
line="$(printf '<== ci %s %s — refused before the cells (%s)' "$1" "$2" "$(date -u '+%H:%M:%SZ')")"
printf '%s\n' "$line"
if [ -n "${NROS_LANE_STEP_RECORD:-}" ]; then
    printf '%s\n' "$line" >> "$NROS_LANE_STEP_RECORD" || true
fi
exit 0
