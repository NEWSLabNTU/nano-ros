#!/usr/bin/env bash
# #5201 — the disk floor's negative controls: an impossible floor refuses
# (exit 1, naming the floor and the remedies), a zero floor and an ordinary one
# pass, and the knob overrides the default.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fail=0
run() {  # <expect-rc> <name> <env...> -- <args>
    local want="$1" name="$2"; shift 2
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    local out rc=0
    out="$(env "${envs[@]}" bash -c 'source "$0/scripts/build/disk-floor.sh"; nros_disk_floor "$@"; echo PASSED' \
        "$here" "$@" 2>&1)" || rc=$?
    if [ "$rc" -eq "$want" ]; then
        echo "  ok   $name"
    else
        echo "  FAIL $name (rc $rc, wanted $want)"; echo "$out" | sed 's/^/       /'; fail=1
    fi
    LAST="$out"
}
run 1 "an impossible floor refuses" X=1 -- t "$here" 999999 NROS_T_FLOOR
case "$LAST" in *"REFUSED"*"999999 GiB floor"*"worktree-prune"*"trim-caches"*"disk-sweep"*) echo "  ok   the refusal names the floor and the remedies";;
    *) echo "  FAIL the refusal text"; fail=1;; esac
run 0 "a floor of 1 GiB passes" X=1 -- t "$here" 1 NROS_T_FLOOR
run 0 "the knob set to 0 turns it off" NROS_T_FLOOR=0 -- t "$here" 999999 NROS_T_FLOOR
run 1 "the knob overrides the default" NROS_T_FLOOR=999999 -- t "$here" 1 NROS_T_FLOOR
[ "$fail" -eq 0 ] && echo "disk-floor tests: OK" || { echo "disk-floor tests: FAILED" >&2; exit 1; }
