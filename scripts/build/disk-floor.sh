#!/usr/bin/env bash
# #5201 — a build or gate entry point refuses to START below a free-space
# floor, and the refusal names what to clean.
#
# A build that runs out of disk mid-link fails as a compile error about
# something else, or as a truncated log, and on a shared host it takes every
# other session's build down with it. Refusing up front costs nothing and says
# what the problem is. `nextest-gates` has had a floor since phase-543 W4; this
# is that floor as ONE helper, so every entry point uses the same check and
# the same remedy text.
#
# Usage (source it, then call):
#   nros_disk_floor <who> <dir> <min-gib> <knob> [<remedy-fn>]
# Exits the CALLER's shell with status 1 when <dir>'s filesystem has less than
# <min-gib> GiB free. `<knob>=<n>` in the environment overrides <min-gib>;
# `<knob>=0` turns the floor off (for a host whose operator chose to).
# <remedy-fn>, default `nros_disk_floor_remedy`, prints the cleanup list; a
# runner job, whose disk is the host's and not a developer's, passes its own
# (scripts/ci/lane-disk-need.sh).
#
# Near the floor (within NROS_DISK_RECLAIM_MARGIN_GIB, default 20) and only
# when NROS_DISK_RECLAIM=1, it first runs `disk-reclaim.py --apply` on the
# caller's own merged worktrees (phase-596 W4). Below the floor it refuses, and the refusal prints `disk-reclaim.py
# --report`: every worktree's build output, owner and merged state, and the
# mount's top-level dirs by owner.
#
# The remedy names, in this order:
#   * this checkout's own gitignored build output and its size;
#   * `just disk-reclaim --apply`, YOUR merged worktrees' build output;
#   * `just worktree-prune`, a dry run listing YOUR worktrees whose work is on
#     main, which `--apply` removes;
#   * `just trim-caches --apply`, this checkout's caches down to their budgets
#     (listed first among the commands: it frees the most without a decision);
#   * `just disk-sweep`, cargo-sweep over your worktrees' target dirs.
# Apart from that reclaim, which deletes only regenerable build output of the
# caller's own merged worktrees, it deletes nothing.

nros_disk_floor() {
    local who="$1" dir="$2" min="$3" knob="$4" remedy="${5:-nros_disk_floor_remedy}" free_kb free_gib
    if [ -n "$knob" ] && [ -n "${!knob:-}" ]; then
        min="${!knob}"
    fi
    [ "$min" -gt 0 ] 2>/dev/null || return 0
    free_kb="$(df -Pk "$dir" 2>/dev/null | awk 'NR==2 {print $4}')"
    case "$free_kb" in
        '' | *[!0-9]*)
            # Cannot measure: say so, and do not refuse on a guess.
            echo "$who: cannot read free space under $dir; skipping the disk floor" >&2
            return 0
            ;;
    esac
    free_gib=$((free_kb / 1048576))
    # Phase-596 W4: near the floor, reclaim the build output of the caller's
    # OWN MERGED worktrees first (scripts/maint/disk-reclaim.py: owner marker,
    # merged at HEAD, idle, not kept warm, ignored build-tool output only,
    # with a tracked-file proof). Only when <dir> is in a checkout, so a
    # TMPDIR floor never reclaims anything; and only down to floor + margin,
    # so a warm merged tree stays warm while there is room.
    # OFF unless NROS_DISK_RECLAIM=1 (GitHub #6736): "own" is the worktree's
    # `nros-owner` marker, which `just setup-worktree` writes for whichever
    # session first sets up an unmarked tree, so an unattended reclaim could
    # empty another session's tree. NROS_DISK_RECLAIM_MARGIN_GIB sets the
    # margin.
    # Both the reclaim and the refusal's disk report are about a developer's
    # own worktrees, so a caller with its own remedy (the runner's lane check,
    # whose disk is the runner's store) gets neither.
    local margin="${NROS_DISK_RECLAIM_MARGIN_GIB:-20}" here developer=0
    here="$(dirname "${BASH_SOURCE[0]}")"
    [ "$remedy" = nros_disk_floor_remedy ] && developer=1
    if [ "$developer" = 1 ] && [ "${NROS_DISK_RECLAIM:-0}" = 1 ] \
        && [ "$free_gib" -lt $((min + margin)) ] \
        && git -C "$dir" rev-parse --show-toplevel >/dev/null 2>&1; then
        echo "$who: $free_gib GiB free under $dir, within ${margin} GiB of the $min GiB floor;" \
            "reclaiming your merged worktrees' build output (NROS_DISK_RECLAIM=1 asked for it)" >&2
        (cd "$dir" && timeout 900 python3 "$here/../maint/disk-reclaim.py" --apply \
            --to-gib $((min + margin))) >&2 || true
        free_kb="$(df -Pk "$dir" 2>/dev/null | awk 'NR==2 {print $4}')"
        free_gib=$((${free_kb:-0} / 1048576))
    fi
    [ "$free_gib" -lt "$min" ] || return 0
    {
        echo "$who: REFUSED — $free_gib GiB free under $dir, below the $min GiB floor (#5201)."
        if [ "$developer" = 1 ]; then
            echo "  Nothing was built. What is using the disk:"
            (cd "$dir" 2>/dev/null && timeout 120 python3 "$here/../maint/disk-reclaim.py" --report) \
                || echo "    (the disk report did not finish)"
            echo "  Free space first; the biggest wins, roughly in order:"
        else
            echo "  Nothing was built. Free space first; the biggest wins, roughly in order:"
        fi
        "$remedy" "$dir" "$knob"
    } >&2
    # Counted (phase-596 W4): one line in this host's disk-incident file. Best
    # effort, bounded, and never in the way of the refusal itself.
    timeout 10 python3 "$(dirname "${BASH_SOURCE[0]}")/../lib/disk_incidents.py" record refused \
        "who=$who" "dir=$dir" "free_gib=$free_gib" "floor_gib=$min" "knob=$knob" >/dev/null || true
    exit 1
}

# nros_disk_floor_remedy <dir> <knob>: the cleanup list, ONE spelling for the
# entry floor above and the during-run guard (scripts/build/disk-guard.py).
nros_disk_floor_remedy() {
    local dir="$1" knob="$2"
    {
        local root
        root="$(git -C "$dir" rev-parse --show-toplevel 2>/dev/null || true)"
        if [ -n "$root" ]; then
            local d sz
            for d in "$root"/target "$root"/target-* "$root"/build; do
                [ -d "$d" ] || continue
                git -C "$root" check-ignore -q "$d" || continue
                sz="$(timeout 20 du -sh "$d" 2>/dev/null | cut -f1)"
                echo "    ${sz:-?}	$d   (gitignored build output of this checkout)"
            done
        fi
        echo "    just trim-caches --apply       # this checkout's build caches, down to their budgets"
        echo "    just disk-reclaim --apply      # YOUR merged worktrees' build output; the worktrees stay"
        echo "    just worktree-prune            # lists YOUR worktrees whose work is on main; --apply removes them"
        echo "    just disk-sweep                # cargo-sweep: artifacts unused for 14 days, in your worktrees"
        echo "  Only if that is not enough: $knob=<n> sets this floor ($knob=0 turns it off)."
    }
}
