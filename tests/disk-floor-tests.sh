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
# Every case runs on a scratch repository, never on "$here": a refusal reports
# what is using the disk, `du` over the checkout's build output and
# disk-reclaim's scan of every worktree of the repository, which is all I/O
# wait and grows with what the caller has built (8 s a refusal on a
# developer host). The text a case checks is the same on any checkout.
scratch="$(dirname "$ev")/repo"
git init -q "$scratch" && git -C "$scratch" -c user.name=t -c user.email=t@t commit -q --allow-empty -m init
git -C "$scratch" update-ref refs/remotes/origin/main HEAD
run 1 "an impossible floor refuses" NROS_DISK_INCIDENTS_FILE="$ev" -- t "$scratch" 999999 NROS_T_FLOOR
case "$LAST" in *"REFUSED"*"999999 GiB floor"*"trim-caches --apply"*"worktree-prune"*"disk-sweep"*"Only if that is not enough: NROS_T_FLOOR="*) echo "  ok   the refusal names the floor and the remedies, cleanup first and the override last";;
    *) echo "  FAIL the refusal text"; fail=1;; esac
if [ "$(grep -c '"kind": "refused"' "$ev" 2>/dev/null)" = 1 ] && nros_grep_q '"floor_gib": 999999' "$ev"; then
    echo "  ok   the refusal is recorded once as a 'refused' disk incident"
else echo "  FAIL the refusal's incident record"; cat "$ev" 2>/dev/null | sed 's/^/       /'; fail=1; fi
run 0 "a floor of 1 GiB passes" NROS_DISK_INCIDENTS_FILE="$ev" -- t "$scratch" 1 NROS_T_FLOOR
[ "$(wc -l <"$ev")" -eq 1 ] && echo "  ok   a passing floor records nothing" || { echo "  FAIL a passing floor recorded an incident"; fail=1; }
blocked="$(dirname "$ev")/file"; : >"$blocked"
run 1 "an unwritable incident file still refuses" NROS_DISK_INCIDENTS_FILE="$blocked/x.jsonl" -- t "$scratch" 999999 NROS_T_FLOOR
run 0 "the knob set to 0 turns it off" NROS_T_FLOOR=0 -- t "$scratch" 999999 NROS_T_FLOOR
run 1 "the knob overrides the default" NROS_T_FLOOR=999999 -- t "$scratch" 1 NROS_T_FLOOR
# The reclaim path, on a scratch repository and nothing else: near the floor it
# runs disk-reclaim (which finds no worktree of this owner there), and below
# it the refusal prints what is using the disk.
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
# GitHub #6735 -- the start floor (`scripts/build/start-floor.sh`): a run's
# measured write plus this host's run guard, its fallbacks, and that a budgets
# file it cannot read REFUSES instead of letting the run start unchecked.
bud="$(dirname "$ev")/budgets"
mkdir -p "$bud"
printf '[floor.big]\nfree_gib = 999999\nsource = "test"\n[floor.none]\nunmeasured = "test"\n[floor.empty]\n[floor.nosource]\nfree_gib = 1\n' >"$bud/ok.toml"
printf '[floor.big\nfree_gib = \n' >"$bud/broken.toml"
start() {  # <expect-rc> <name> <env...> -- <run> <knob> [<fallback>]
    local want="$1" name="$2"; shift 2
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    local out rc=0
    out="$(cd "$scratch" && env NROS_DISK_INCIDENTS_FILE="$(dirname "$ev")/start.jsonl" "${envs[@]}" \
        bash -c 'source "$0/scripts/build/start-floor.sh"; nros_start_floor t "$@"; echo PASSED' "$here" "$@" 2>&1)" || rc=$?
    if [ "$rc" -eq "$want" ]; then echo "  ok   $name"
    else echo "  FAIL $name (rc $rc, wanted $want)"; echo "$out" | sed 's/^/       /'; fail=1; fi
    LAST="$out"
}
start 1 "a measured floor too big for the disk refuses" NROS_CACHE_BUDGETS_FILE="$bud/ok.toml" -- big NROS_T_START
case "$LAST" in *"needs "*" GiB free to start"*"REFUSED"*) echo "  ok   it says what the run needs before refusing";;
    *) echo "  FAIL the start floor's refusal text"; echo "$LAST" | sed 's/^/       /'; fail=1;; esac
start 1 "unmeasured with a fixed fallback uses the fallback" NROS_CACHE_BUDGETS_FILE="$bud/ok.toml" -- none NROS_T_START 999999
start 0 "unmeasured with no fallback checks the run guard alone" NROS_CACHE_BUDGETS_FILE="$bud/ok.toml" NROS_DISK_GUARD_MIN_FREE_GIB=1 -- none NROS_T_START
case "$LAST" in *"run guard (1 GiB) alone"*) echo "  ok   and says so";;
    *) echo "  FAIL the guard-alone note"; echo "$LAST" | sed 's/^/       /'; fail=1;; esac
start 1 "a budgets file it cannot read refuses (never fail-open)" NROS_CACHE_BUDGETS_FILE="$bud/broken.toml" -- big NROS_T_START
case "$LAST" in *"cannot read the \`big\` start floor"*) echo "  ok   naming the failure";;
    *) echo "  FAIL the unreadable-budgets refusal text"; echo "$LAST" | sed 's/^/       /'; fail=1;; esac
# GitHub #6838 follow-up: unmeasured is STATED, never inferred from absence.
# A kind with no entry (a typo, a forgotten table) and an entry that states
# neither a measurement nor why there is none both refuse; with a fixed
# fallback given they must not reach it.
for k in missing empty nosource; do
    start 1 "a floor that is not stated refuses ($k)" NROS_CACHE_BUDGETS_FILE="$bud/ok.toml" -- "$k" NROS_T_START 1
    case "$LAST" in *"cannot read the \`$k\` start floor"*"exited 5"*) ;;
        *) echo "  FAIL the refusal names the unstated floor ($k)"; echo "$LAST" | sed 's/^/       /'; fail=1;; esac
done
start 0 "an explicit override still decides when the file cannot be read" NROS_CACHE_BUDGETS_FILE="$bud/broken.toml" NROS_T_START=1 -- big NROS_T_START
# Where it is called, read from the recipes themselves: the gate checks before
# waiting for the lock AND again once it holds it; `ci quick` checks under its
# lock; the fixture build checks its lane.
ci_just="$here/just/ci.just"
body() { awk -v r="$1" '$0 ~ "^" r "( |:)" { on = 1; next } on && /^[^ \t#]/ { exit } on' "$2"; }
if nros_grep_q -E '^gate: .*_gate-start-floor' "$ci_just" \
    && nros_grep_q -F 'just ci::_gate-start-floor' <<<"$(body _gate-inner "$ci_just")" \
    && nros_grep_q -F 'nros_start_floor "ci gate" gate' <<<"$(body _gate-start-floor "$ci_just")"; then
    echo "  ok   \`ci gate\` checks its start floor before the lock and again under it"
else echo "  FAIL \`ci gate\` checks its start floor before the lock and again under it"; fail=1; fi
if nros_grep_q -F 'nros_start_floor "ci quick" quick' <<<"$(body _quick-inner "$ci_just")"; then
    echo "  ok   \`ci quick\` checks its start floor under its lock"
else echo "  FAIL \`ci quick\` checks its start floor under its lock"; fail=1; fi
if nros_grep_q -F 'nros_start_floor build-test-fixtures "fixtures-$lane"' <<<"$(body _require-fixture-disk-floor "$here/justfile")"; then
    echo "  ok   the fixture build checks its lane's start floor"
else echo "  FAIL the fixture build checks its lane's start floor"; fail=1; fi
# GitHub #7005: `just build-test-fixtures lane=tier1` hands the recipe the
# string `lane=tier1`, and the floor key was built from it raw, so every
# scheduled fixture lane asked for `[floor.fixtures-lane=tier1]` and stopped.
# Both spellings must name the same floor; an unknown lane refuses as a lane.
printf '[floor.fixtures-tier1]\nfree_gib = 1\nsource = "test"\n' > "$bud/lane.toml"
for sp in tier1 lane=tier1; do
    rc=0
    out="$(cd "$here" && NROS_CACHE_BUDGETS_FILE="$bud/lane.toml" NROS_DISK_GUARD_MIN_FREE_GIB=0 \
        NROS_QUIET_ACTIVATE=1 just _require-fixture-disk-floor "$sp" 2>&1)" || rc=$?
    case "$rc:$out" in
    0:*"[floor.fixtures-tier1]"*) echo "  ok   the fixture build's floor for \`$sp\` is [floor.fixtures-tier1]" ;;
    *) echo "  FAIL the fixture build's floor for \`$sp\` (rc $rc)"; echo "$out" | sed 's/^/       /'; fail=1 ;;
    esac
done
rc=0
out="$(cd "$here" && NROS_CACHE_BUDGETS_FILE="$bud/lane.toml" NROS_DISK_GUARD_MIN_FREE_GIB=0 \
    NROS_QUIET_ACTIVATE=1 just _require-fixture-disk-floor lane=bogus 2>&1)" || rc=$?
case "$out" in
*"unknown lane 'bogus'"*) echo "  ok   an unknown lane refuses as a lane, not as a missing floor" ;;
*) echo "  FAIL an unknown lane refuses as a lane (rc $rc)"; echo "$out" | sed 's/^/       /'; fail=1 ;;
esac
# Every run kind a start check names has a stated entry, and no entry is
# unused. The kinds are read from the call sites (`nros_start_floor <who>
# <kind>`), with the fixture build's `$lane` expanded over the lane list
# that `build-test-fixtures` validates against (scripts/build/fixture-lane.sh).
lanes="$(sed -n 's/^_NROS_LANES="\(.*\)"$/\1/p' "$here/scripts/build/fixture-lane.sh")"
called="$(grep -ho 'nros_start_floor  *[^ ]*  *"\{0,1\}[A-Za-z0-9{}$_.-]*' "$here/justfile" "$here"/just/*.just \
    | awk '{print $3}' | tr -d '"' | sort -u)"
kinds=""
for k in $called; do
    case "$k" in
    *'$lane'*) for l in $lanes; do kinds="$kinds ${k//\$lane/$l}"; done ;;
    *) kinds="$kinds $k" ;;
    esac
done
cover_fail=0
entries="$(python3 -c '
import sys
try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib
print(" ".join(tomllib.load(open(sys.argv[1], "rb")).get("floor", {})))' "$here/.config/cache-budgets.toml")" \
    || entries=""
if [ -z "$lanes" ] || [ -z "$entries" ] || [ "$(wc -w <<<"$called")" -lt 3 ]; then
    echo "  FAIL could not read the lane list, the floors or the start checks" \
        "(lanes: '$lanes', floors: '$entries', calls: '$called')"
    cover_fail=1
fi
for k in $kinds; do
    rc=0
    python3 "$here/scripts/build/trim-caches.py" --floor "$k" >/dev/null 2>&1 || rc=$?
    case "$rc" in
    0 | 4) ;;
    *) echo "  FAIL the \`$k\` run's floor is not stated in .config/cache-budgets.toml (--floor exit $rc)"; cover_fail=1 ;;
    esac
done
for e in $entries; do
    case " $kinds " in *" $e "*) ;; *) echo "  FAIL [floor.$e] is named by no start check"; cover_fail=1 ;; esac
done
if [ "$cover_fail" -eq 0 ]; then
    echo "  ok   every start check's run kind ($(wc -w <<<"$kinds")) states its floor, and no entry is unused"
else
    fail=1
fi
[ "$fail" -eq 0 ] && echo "disk-floor tests: OK" || { echo "disk-floor tests: FAILED" >&2; exit 1; }
