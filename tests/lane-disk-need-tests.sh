#!/usr/bin/env bash
# phase-596 W4 (#5201): the lane disk-need check's negative controls. A lane
# whose measured need cannot fit refuses (exit 1, naming the need, the
# measurement and the runner remedy, one incident recorded); one that fits
# passes; a lane with no row falls back to the floor alone and says so; the
# knob overrides and 0 turns it off; a malformed row is a usage error, never a
# silent pass.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/grep-q.sh"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
fail=0
export NROS_DISK_INCIDENTS_FILE="$t/incidents.jsonl"
printf '# lane\tneed_gib\tmeasured\nhuge\t999999\trun 1 (test)\nsmall\t1\trun 2 (test)\nbad\t12x\trun 3 (test)\n' > "$t/needs.tsv"
export NROS_LANE_DISK_NEEDS_FILE="$t/needs.tsv"

run() {  # <expect-rc> <name> <env...> -- <args>
    local want="$1" name="$2"; shift 2
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    local rc=0
    LAST="$(env "${envs[@]}" bash "$here/scripts/ci/lane-disk-need.sh" "$@" 2>&1)" || rc=$?
    if [ "$rc" -eq "$want" ]; then echo "  ok   $name"
    else echo "  FAIL $name (rc $rc, wanted $want)"; echo "$LAST" | sed 's/^/       /'; fail=1; fi
}

echo "lane-disk-need tests:"
run 1 "a lane whose measured need cannot fit refuses" NROS_DISK_GUARD_MIN_FREE_GIB=10 -- huge "$t"
case "$LAST" in *"999999 GiB (measured: run 1 (test))"*"REFUSED"*"1000009 GiB floor"*"docker system df"*"runner-store.sh"*)
    echo "  ok   the refusal names the need, its measurement, need+floor and the runner remedy" ;;
    *) echo "  FAIL the refusal text"; echo "$LAST" | sed 's/^/       /'; fail=1 ;; esac
nros_grep_q -- 'worktree-prune' <<<"$LAST" && { echo "  FAIL a runner refusal names developer remedies"; fail=1; } \
    || echo "  ok   no developer remedy in a runner refusal"
if [ "$(grep -c '"kind": "refused"' "$t/incidents.jsonl" 2>/dev/null)" = 1 ]; then
    echo "  ok   the refusal is recorded once as a disk incident"
else echo "  FAIL the refusal's incident record"; fail=1; fi
run 0 "a lane whose need fits passes" NROS_DISK_GUARD_MIN_FREE_GIB=0 -- small "$t"
nros_grep_q 'lane-disk-need: OK' <<<"$LAST" && echo "  ok   and says OK" || { echo "  FAIL no OK line"; fail=1; }
run 0 "a lane with no row checks the floor alone" NROS_DISK_GUARD_MIN_FREE_GIB=1 -- nosuch "$t"
nros_grep_q 'no measured need' <<<"$LAST" && echo "  ok   and says it has no measured need" \
    || { echo "  FAIL the unmeasured lane is not reported"; fail=1; }
run 1 "a lane with no row still refuses below the floor" NROS_DISK_GUARD_MIN_FREE_GIB=999999 -- nosuch "$t"
run 0 "the knob set to 0 turns the check off" NROS_LANE_DISK_NEED_GIB=0 -- huge "$t"
run 1 "the knob overrides need+floor" NROS_LANE_DISK_NEED_GIB=999999 -- small "$t"
run 2 "a malformed need is a usage error" -- bad "$t"
run 2 "a malformed floor is a usage error" NROS_DISK_GUARD_MIN_FREE_GIB=ten -- small "$t"
run 2 "no lane is a usage error" --
# The shipped table parses, and every row is a measured whole number.
unset NROS_LANE_DISK_NEEDS_FILE
run 0 "the shipped table's tier1 row parses" NROS_LANE_DISK_NEED_GIB=0 -- tier1 "$t"
nros_grep_q -E 'lane tier1 needs [0-9]+ GiB \(measured: run [0-9]+' <<<"$LAST" \
    && echo "  ok   and names the run that measured it" || { echo "  FAIL tier1 row: $LAST"; fail=1; }

[ "$fail" -eq 0 ] && echo "lane-disk-need tests: OK" || { echo "lane-disk-need tests: FAILED" >&2; exit 1; }
