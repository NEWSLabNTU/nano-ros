#!/usr/bin/env bash
# GitHub #7131 -- run a command that fetches from GitHub, and run it again
# when the fetch fails for a reason that is about the network, not the tree.
#
#   scripts/ci/net-retry.sh [--attempts N] [--timeout SECONDS]
#                           [--retry-on CODE[,CODE…]] -- <command…>
#
# On 2026-12-18, in two windows (~20:00Z and ~22:30Z), GitHub refused or
# stalled fetches: "Connection refused", HTTP 503, "bad pack header", "early
# EOF", and "SSL connection timeout". A dozen runs went red with no defect
# in them, and the merge queue ejected entries for it. Two things about
# those failures set the shape of this helper:
#
# - They were transient. Each window lasted minutes, so a second try a
#   minute or two later succeeds. The waits here are 30, 60 and 120 s:
#   210 s in all, the same order as `install-just.sh`'s 255 s budget.
# - The SSL timeouts did not fail fast. Each clone hung for 5 min (curl's
#   default connect timeout) before git gave up, so a retry alone would cost
#   5 min per attempt. Every attempt runs under `timeout`, and git is told to
#   abandon a transfer that stalls (`GIT_HTTP_LOW_SPEED_*`), so a hang ends
#   as a failure the next attempt can repair.
#
# The command must be safe to run again after a partial run. `git submodule
# update --init` and `nros setup --source/--tool` are: each skips what is
# already in place and resumes what is not.
#
# This retries ANY failure, not only network ones: telling them apart from
# exit codes is not possible (git exits 128 for a refused connection and for
# a missing commit alike). A real failure therefore costs 210 s more before it
# reports, and reports the same way: the last attempt's exit status and
# output. A caller that CAN tell them apart passes `--retry-on`: only those
# exit statuses (plus 124, a timed-out attempt) are retried, and any other
# failure returns at once. `submodule-commits-reachable.sh` does this, because
# its selftest proves an unreachable pin fails, and that answer must not wait
# out 210 s of retries. Each retry prints a `::warning::`, so a fetch that needed one shows
# on the run's summary and is never silently absorbed.

set -euo pipefail

# The repo's one deadline spelling: SIGTERM, then SIGKILL after a grace.
. "$(dirname "${BASH_SOURCE[0]}")/../lib/deadline.sh"

attempts=4
per_attempt=900
retry_on=""
while [ $# -gt 0 ]; do
    case "$1" in
        --attempts) attempts="$2"; shift 2 ;;
        --timeout) per_attempt="$2"; shift 2 ;;
        --retry-on) retry_on=",$2,124,"; shift 2 ;;
        --) shift; break ;;
        *) echo "net-retry: unknown option $1 (usage: net-retry.sh [--attempts N] [--timeout S] [--retry-on CODES] -- cmd…)" >&2; exit 2 ;;
    esac
done
if [ $# -eq 0 ]; then
    echo "net-retry: no command (usage: net-retry.sh [--attempts N] [--timeout S] [--retry-on CODES] -- cmd…)" >&2
    exit 2
fi

# A transfer below 1 KB/s for 60 s is abandoned rather than waited out.
export GIT_HTTP_LOW_SPEED_LIMIT="${GIT_HTTP_LOW_SPEED_LIMIT:-1000}"
export GIT_HTTP_LOW_SPEED_TIME="${GIT_HTTP_LOW_SPEED_TIME:-60}"

waits=(30 60 120)
n=1
while :; do
    rc=0
    "${NROS_DEADLINE[@]}" "$per_attempt" "$@" || rc=$?
    if [ "$rc" -eq 0 ]; then
        exit 0
    fi
    if [ -n "$retry_on" ] && [[ "$retry_on" != *",$rc,"* ]]; then
        exit "$rc"
    fi
    if [ "$n" -ge "$attempts" ]; then
        echo "net-retry: \`$*\` failed $n time(s); the last exit status was $rc" >&2
        exit "$rc"
    fi
    wait_s="${waits[$((n - 1))]:-120}"
    if [ "$rc" -eq 124 ]; then
        why="timed out after ${per_attempt} s"
    else
        why="exited $rc"
    fi
    echo "::warning::net-retry: attempt $n of $attempts of \`$*\` $why; retrying in ${wait_s} s (GitHub #7131)"
    sleep "$wait_s"
    n=$((n + 1))
done
