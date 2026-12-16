#!/usr/bin/env bash
# GitHub #6735 -- the free space a run needs to START, as ONE helper for every
# entry point (`ci gate` before and after its lock, `ci quick`, the fixture
# build). Source it, then call:
#
#   nros_start_floor <who> <run> <knob> [<fallback-gib>]
#
# The number is `trim-caches.py --start-free <run>`: the run's measured peak
# write (`[floor.<run>]` in .config/cache-budgets.toml) plus this host's
# during-run guard. When the run's entry STATES it is unmeasured
# (`unmeasured = "<why>"`, exit 4) it falls back to <fallback-gib>, or to the
# guard alone when none is given. Any OTHER failure to answer refuses, naming
# it: a kind with no entry or one that states neither (exit 5, so a misspelt
# table never reads as unmeasured), an unreadable budgets file, a crash. A
# start check that cannot read its number must not let the run start unchecked.
# Then `nros_disk_floor` checks the checkout's filesystem, with its remedy
# text and <knob> as the override.

nros_start_floor() {
    local who="$1" run="$2" knob="$3" fallback="${4:-}" here min rc=0 err
    here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    # shellcheck source=scripts/build/disk-floor.sh
    source "$here/disk-floor.sh"
    err="$(mktemp)"
    min="$(python3 "$here/trim-caches.py" --start-free "$run" 2>"$err")" || rc=$?
    if [ "$rc" -eq 4 ]; then
        if [ -n "$fallback" ]; then
            min="$fallback"
            echo "$who: the \`$run\` floor is unmeasured; using the fixed ${min} GiB"
        else
            rc=0
            min="$(python3 "$here/trim-caches.py" --guard 2>"$err")" || rc=$?
            if [ "$rc" -ne 0 ] || [ -z "$min" ]; then
                echo "$who: REFUSED -- cannot read this host's run guard:" >&2
                sed 's/^/  /' "$err" >&2
                rm -f "$err"
                exit 1
            fi
            echo "$who: the \`$run\` floor is unmeasured; checking this host's run guard (${min} GiB) alone"
        fi
    elif [ "$rc" -ne 0 ] || [ -z "$min" ]; then
        echo "$who: REFUSED -- cannot read the \`$run\` start floor (trim-caches.py --start-free exited $rc):" >&2
        sed 's/^/  /' "$err" >&2
        echo "  Fix .config/cache-budgets.toml, or set $knob=<n> to state the floor by hand." >&2
        rm -f "$err"
        # An explicit override still decides, as it does for the check below.
        if [ -n "${!knob:-}" ]; then
            min="${!knob}"
        else
            exit 1
        fi
    else
        echo "$who: needs ${min} GiB free to start: the measured \`$run\` peak write ([floor.$run], .config/cache-budgets.toml) plus this host's run guard (NROS_DISK_GUARD_MIN_FREE_GIB)"
    fi
    rm -f "$err"
    nros_disk_floor "$who" "$PWD" "$min" "$knob"
}
