#!/usr/bin/env bash
#
# phase-596 W4 (#5201): refuse a runner job up front when its workspace cannot
# hold the lane's fixture build.
#
#   scripts/ci/lane-disk-need.sh <lane> [<dir>]
#
# On 2026-12-10 tier 1 on newslab-118 started with ~158 GiB free, built for
# about 40 minutes, and was stopped by the during-run guard at 9 GiB free
# (#6177). The build needs ~153 GiB, so the outcome was decided before the
# first compile. This step asks that question first: it fails the job when
# <dir>'s filesystem (default: the cwd, the job's fixture tree) has less free
# space than the lane's MEASURED need (scripts/ci/lane-disk-needs.tsv) plus the
# during-run guard's floor, which is what the build may use before the guard
# stops it anyway.
#
# Run it after the workspace is clean (after `fixture-tree.sh sync`) and before
# `just setup`. A lane with no measured row is checked against the floor
# alone, and the output says so: a guessed need would refuse jobs that fit.
#
# Knobs:
#   NROS_LANE_DISK_NEED_GIB          replaces need+floor; 0 turns the check off
#   NROS_DISK_GUARD_MIN_FREE_GIB     the guard's floor (default 10), added here
#   NROS_LANE_DISK_NEEDS_FILE        the table (default: beside this script)
#
# Exit: 0 room, 1 refused (one `refused` disk incident is recorded), 2 usage or
# a malformed table row.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/../build/disk-floor.sh"

lane="${1:-}"
dir="${2:-.}"
[ -n "$lane" ] || { echo "usage: lane-disk-need.sh <lane> [<dir>]" >&2; exit 2; }
table="${NROS_LANE_DISK_NEEDS_FILE:-$HERE/lane-disk-needs.tsv}"
floor="${NROS_DISK_GUARD_MIN_FREE_GIB:-10}"
case "$floor" in '' | *[!0-9]*) echo "lane-disk-need: NROS_DISK_GUARD_MIN_FREE_GIB='$floor' is not a whole number of GiB" >&2; exit 2 ;; esac

need="" measured=""
if [ -r "$table" ]; then
    while IFS=$'\t' read -r l n m; do
        case "$l" in '' | '#'*) continue ;; esac
        [ "$l" = "$lane" ] || continue
        case "$n" in
            '' | *[!0-9]*)
                echo "lane-disk-need: $table: lane '$lane' has need '$n', not a whole number of GiB" >&2
                exit 2
                ;;
        esac
        need="$n" measured="$m"
        break
    done < "$table"
fi

if [ -n "$need" ]; then
    min=$((need + floor))
    echo "lane-disk-need: lane $lane needs $need GiB (measured: $measured) + the $floor GiB guard floor = $min GiB free under $dir"
else
    min="$floor"
    echo "lane-disk-need: lane $lane has no measured need in $table; checking the $floor GiB floor alone"
fi

# The cleanup list for a RUNNER host: the developer remedies (worktree-prune,
# disk-sweep) name trees no runner job has. Freeing the host is the operator's
# call, so this lists where the space goes and deletes nothing.
lane_disk_remedy() {
    local d="$1" knob="$2"
    echo "    this job's lane needs the space above; nothing was set up or built."
    echo "    on the runner host (operator):"
    echo "      df -h $d; docker system df     # images and volumes; pruning is the operator's decision"
    echo "      scripts/ci/runner-store.sh      # the runner's persistent stores and their sizes"
    echo "    a lane's need is measured in scripts/ci/lane-disk-needs.tsv; $knob=<n> overrides need+floor."
}

nros_disk_floor "lane-disk-need ($lane)" "$dir" "$min" NROS_LANE_DISK_NEED_GIB lane_disk_remedy
echo "lane-disk-need: OK"
