#!/usr/bin/env bash
# #5201 — the disk floor's negative controls: an impossible floor refuses
# (exit 1, naming the floor and the remedies), a zero floor and an ordinary one
# pass, and the knob overrides the default.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/grep-q.sh"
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
ev="$(mktemp -d)/incidents.jsonl"; trap 'rm -rf "$(dirname "$ev")"' EXIT
# The floor reclaims the caller's merged worktrees' build output near the floor
# (phase-596 W4). Run against "$here", that is the CALLER'S REAL worktrees: on
# 2026-12-10 the first run of these cases reclaimed 16 of the author's own.
# Every case on "$here" turns it off; the reclaim path runs on a scratch repo
# below.
export NROS_DISK_RECLAIM=0
# Every refusal below records an incident: none may land in the caller's real file.
export NROS_DISK_INCIDENTS_FILE="$(dirname "$ev")/others.jsonl"
run 1 "an impossible floor refuses" NROS_DISK_INCIDENTS_FILE="$ev" -- t "$here" 999999 NROS_T_FLOOR
case "$LAST" in *"REFUSED"*"999999 GiB floor"*"worktree-prune"*"trim-caches"*"disk-sweep"*) echo "  ok   the refusal names the floor and the remedies";;
    *) echo "  FAIL the refusal text"; fail=1;; esac
if [ "$(grep -c '"kind": "refused"' "$ev" 2>/dev/null)" = 1 ] && nros_grep_q '"floor_gib": 999999' "$ev"; then
    echo "  ok   the refusal is recorded once as a 'refused' disk incident"
else echo "  FAIL the refusal's incident record"; cat "$ev" 2>/dev/null | sed 's/^/       /'; fail=1; fi
run 0 "a floor of 1 GiB passes" NROS_DISK_INCIDENTS_FILE="$ev" -- t "$here" 1 NROS_T_FLOOR
[ "$(wc -l <"$ev")" -eq 1 ] && echo "  ok   a passing floor records nothing" || { echo "  FAIL a passing floor recorded an incident"; fail=1; }
blocked="$(dirname "$ev")/file"; : >"$blocked"
run 1 "an unwritable incident file still refuses" NROS_DISK_INCIDENTS_FILE="$blocked/x.jsonl" -- t "$here" 999999 NROS_T_FLOOR
run 0 "the knob set to 0 turns it off" NROS_T_FLOOR=0 -- t "$here" 999999 NROS_T_FLOOR
run 1 "the knob overrides the default" NROS_T_FLOOR=999999 -- t "$here" 1 NROS_T_FLOOR
# The reclaim path, on a scratch repository and nothing else: near the floor it
# runs disk-reclaim (which finds no worktree of this owner there), and below
# it the refusal prints what is using the disk.
scratch="$(dirname "$ev")/repo"
git init -q "$scratch" && git -C "$scratch" -c user.name=t -c user.email=t@t commit -q --allow-empty -m init
git -C "$scratch" update-ref refs/remotes/origin/main HEAD
out="$(cd "$scratch" && env NROS_DISK_RECLAIM=1 NROS_WORKTREE_OWNER=disk-floor-test \
    NROS_DISK_INCIDENTS_FILE="$(dirname "$ev")/scratch.jsonl" \
    bash -c 'source "$0/scripts/build/disk-floor.sh"; nros_disk_floor t "$1" 999999 NROS_T_FLOOR' \
    "$here" "$scratch" 2>&1)"; rc=$?
case "$out" in *"reclaiming your merged worktrees"*) echo "  ok   near the floor it reclaims first";;
    *) echo "  FAIL near the floor it reclaims first"; echo "$out" | sed 's/^/       /'; fail=1;; esac
case "$rc:$out" in 1:*"What is using the disk"*"Worktrees of this repository"*"disk-reclaim --apply"*)
    echo "  ok   the refusal names what is using the disk";;
    *) echo "  FAIL the refusal names what is using the disk (rc $rc)"; echo "$out" | sed 's/^/       /'; fail=1;; esac
out="$(cd "$scratch" && env NROS_DISK_RECLAIM=0 NROS_DISK_INCIDENTS_FILE="$(dirname "$ev")/scratch.jsonl" \
    bash -c 'source "$0/scripts/build/disk-floor.sh"; nros_disk_floor t "$1" 999999 NROS_T_FLOOR' \
    "$here" "$scratch" 2>&1)"
case "$out" in *"reclaiming"*) echo "  FAIL NROS_DISK_RECLAIM=0 still reclaimed"; fail=1;;
    *) echo "  ok   NROS_DISK_RECLAIM=0 skips the reclaim";; esac
# GitHub #6736 -- unset, the floor reclaims nothing: the owner marker it would
# trust can name a session that never made the tree.
out="$(cd "$scratch" && env -u NROS_DISK_RECLAIM NROS_DISK_INCIDENTS_FILE="$(dirname "$ev")/scratch.jsonl" \
    bash -c 'source "$0/scripts/build/disk-floor.sh"; nros_disk_floor t "$1" 999999 NROS_T_FLOOR' \
    "$here" "$scratch" 2>&1)"
case "$out" in *"reclaiming"*) echo "  FAIL an unset NROS_DISK_RECLAIM reclaimed"; fail=1;;
    *) echo "  ok   unset, the floor reclaims nothing";; esac
[ "$fail" -eq 0 ] && echo "disk-floor tests: OK" || { echo "disk-floor tests: FAILED" >&2; exit 1; }
