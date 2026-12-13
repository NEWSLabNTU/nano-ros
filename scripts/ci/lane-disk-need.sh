#!/usr/bin/env bash
#
# phase-596 W4 (#5201): refuse a runner job up front when its workspace cannot
# hold the lane's fixture build.
#
#   scripts/ci/lane-disk-need.sh <lane> [<dir>]
#   scripts/ci/lane-disk-need.sh --record <lane> [<dir>]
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
# THE NEED IS THE LANE'S OWN RECORD where there is one (#6177). `--record`,
# run after a lane's `just build <lane>` succeeded, measures <dir> (the
# fixture tree, the same quantity the table's rows measured) and appends it to
# this host's record. The check then needs the larger of the table's row and
# the most this lane used in its last RECENT recorded builds on this host. So
# when the fixture set grows, the next job here refuses up front at the new
# size, and nobody has to notice and re-measure the table first. The table
# stays as the floor for a host that has not completed a build yet. A record
# never lowers the need below the table, so a lane that shrank keeps the
# table's number until someone lowers the row (on purpose).
#
# The record is per user and per host, beside the disk incidents
# (scripts/lib/disk_incidents.py): ${XDG_STATE_HOME:-~/.local/state}/nano-ros/
# lane-disk-peaks.tsv, which on a contained runner is a persistent volume.
# Recording is best effort and never fails its job: a full disk is exactly when
# the write may fail, and the build has already happened.
#
# Knobs:
#   NROS_LANE_DISK_NEED_GIB          replaces need+floor; 0 turns the check off
#   NROS_DISK_GUARD_MIN_FREE_GIB     the guard's floor (default 10), added here
#   NROS_LANE_DISK_NEEDS_FILE        the table (default: beside this script)
#   NROS_LANE_DISK_PEAKS_FILE        this host's record (default: above)
#
# Exit: 0 room, 1 refused (one `refused` disk incident is recorded), 2 usage or
# a malformed table row.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/../build/disk-floor.sh"

peaks_file() {
    if [ -n "${NROS_LANE_DISK_PEAKS_FILE:-}" ]; then
        echo "$NROS_LANE_DISK_PEAKS_FILE"
    else
        echo "${XDG_STATE_HOME:-$HOME/.local/state}/nano-ros/lane-disk-peaks.tsv"
    fi
}
# How many of a lane's latest records the check reads: recent enough to follow
# the fixture set, more than one so a build that was short (a partial run that
# still exited 0) cannot lower what the next job asks for.
RECENT=5

record=0
if [ "${1:-}" = "--record" ]; then
    record=1
    shift
fi
lane="${1:-}"
dir="${2:-.}"
[ -n "$lane" ] || { echo "usage: lane-disk-need.sh [--record] <lane> [<dir>]" >&2; exit 2; }

if [ "$record" = 1 ]; then
    # Best effort, always exit 0: see "THE NEED IS THE LANE'S OWN RECORD".
    kb="$(du -sk "$dir" 2>/dev/null | awk '{print $1}')"
    case "$kb" in
        '' | *[!0-9]*)
            echo "lane-disk-need: --record: cannot measure $dir; nothing recorded" >&2
            exit 0
            ;;
    esac
    gib=$(((kb + 1048575) / 1048576))
    f="$(peaks_file)"
    when="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    what="${GITHUB_RUN_ID:+run $GITHUB_RUN_ID }${GITHUB_SHA:+at ${GITHUB_SHA:0:10} }on $(hostname 2>/dev/null || echo '?')"
    if mkdir -p "$(dirname "$f")" 2>/dev/null &&
        printf '%s\t%s\t%s\t%s\n' "$lane" "$gib" "$when" "$what" >>"$f" 2>/dev/null; then
        echo "lane-disk-need: recorded lane $lane at $gib GiB ($dir, $what) in $f"
    else
        echo "lane-disk-need: --record: could not write $f; nothing recorded" >&2
    fi
    exit 0
fi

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

# The most this lane used in its last RECENT recorded builds on this host. A
# malformed record line is skipped, never trusted and never fatal: the record
# is a raise over the table, and the table still holds.
recorded="" recorded_what=""
peaks="$(peaks_file)"
if [ -r "$peaks" ]; then
    # A failed read leaves no record, which the table still covers.
    if top="$(awk -F'\t' -v l="$lane" '$1 == l && $2 ~ /^[0-9]+$/ {print $2 "\t" $3 " " $4}' "$peaks" |
        tail -n "$RECENT" | sort -t$'\t' -k1,1n | tail -n 1)" && [ -n "$top" ]; then
        recorded="${top%%$'\t'*}"
        recorded_what="${top#*$'\t'}"
    fi
fi

if [ -n "$recorded" ] && { [ -z "$need" ] || [ "$recorded" -gt "$need" ]; }; then
    min=$((recorded + floor))
    echo "lane-disk-need: lane $lane needs $recorded GiB (recorded on this host: $recorded_what, the most of its last $RECENT builds; table: ${need:-none}) + the $floor GiB guard floor = $min GiB free under $dir"
elif [ -n "$need" ]; then
    min=$((need + floor))
    echo "lane-disk-need: lane $lane needs $need GiB (measured: $measured${recorded:+; recorded on this host: at most $recorded}) + the $floor GiB guard floor = $min GiB free under $dir"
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
