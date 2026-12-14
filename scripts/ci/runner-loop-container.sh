#!/usr/bin/env bash
#
# Keep an EPHEMERAL CONTAINED runner available: fresh container, one job, repeat.
#
#   NROS_RUNNER_NAME=<unique> scripts/ci/runner-loop-container.sh <labels> [--once] [--max N] [--check]
#   (to stop it without killing a job: scripts/ci/runner-drain.sh, below)
#   (the name is REQUIRED — it is the GitHub registration; scripts/lib/runner-name.sh)
#
# This is `runner-loop.sh` for the contained path, and the two differ in exactly
# one way that matters: the bare-host loop re-registers a runner that stays
# installed, while this one starts a NEW CONTAINER per job. Everything a job
# wrote to the container's writable layer is gone before the next one starts,
# which is the property that stops the orphan and disk rot a persistent runner
# accumulates (71 orphaned processes, oldest ten days, measured on ours).
#
# WHY A LOOP AT ALL. `--ephemeral` retires the runner after one job, and `L3
# (cross build + link)` is a REQUIRED check that only a self-hosted runner
# satisfies. With no runner to take the next entry, the merge queue does not
# fail — it WAITS, forever, which looks like GitHub being slow.
#
# WHAT PERSISTS ACROSS ITERATIONS is only what is in a named volume: the SDK
# store, the cargo and sccache caches, `_work`, and the nano-ros checkout the
# label gate reads. Those are populated ONCE by `runner-bootstrap.sh`, outside
# this loop, because provisioning per job would pay for it per job.
#
# THE EXIT CODES ARE THE DESIGN. A container exiting is ambiguous on its own —
# it finished a job, or it could never have worked. The entrypoint distinguishes
# them: 78 (EX_CONFIG) means the labels are not true here, and no number of
# restarts will make them true. Restarting on 78 is a storm against whatever is
# broken; stopping on 0 leaves the queue hanging. So:
#
#     0   job done            -> sweep, start a fresh container
#     75  token refused       -> mint again (own budget: a bad API minute)
#     78  labels not true     -> re-provision ONCE, then STOP if still untrue
#     *   run.sh failed       -> back off, and stop after 3 IN A ROW
#
# The third case is a compromise with evidence on both sides: a single failure
# is usually a transient registration or network error and retrying is right; a
# permanent one retried forever is the storm again. Three consecutive failures
# is the line, and the container runs in the FOREGROUND, so its own output is
# already on this loop's stdout — there is no dead container to fish logs out of
# afterwards, which is the other half of why `--attach` exists.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ENGINE="${NROS_CONTAINER_ENGINE:-docker}"
LABELS="" ONCE=0 MAX=0 CHECK=0 N=0 FAILS=0 HEALED=0 MINT_FAILS=0
MAX_CONSECUTIVE_FAILURES=3

while [ $# -gt 0 ]; do
    case "$1" in
        --once)  ONCE=1 ;;
        --max)   MAX="${2:?--max needs a count}"; shift ;;
        --check|--dry-run) CHECK=1 ;;
        -h|--help) sed -n '2,40p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        -*) echo "runner-loop-container: unknown option '$1'" >&2; exit 2 ;;
        *)  LABELS="$1" ;;
    esac
    shift
done
. "$REPO_ROOT/scripts/lib/runner-name.sh"
. "$REPO_ROOT/scripts/lib/deadline.sh"
NAME="$(nros_require_runner_name runner-loop-container)"
DRAIN_FILE="$(nros_runner_drain_file "$NAME")"
[ -n "$LABELS" ] || { echo "runner-loop-container: need <labels>" >&2; exit 2; }
LABELS="${LABELS// /,}"

# #6193 -- timestamped, so a gap between "job finished" and the next
# registration can be split by step from the loop's log.
say() { echo "runner-loop-container: $(date -u +%FT%TZ) $*"; }

# The repo, resolved the way `runner-up.sh` resolves it: from the ORIGIN remote,
# never a hardcoded default, so a fork's operator does not silently attach a
# runner to somebody else's repo.
REPO="${GH_REPO:-}"
if [ -z "$REPO" ] && command -v gh >/dev/null 2>&1; then
    REPO="$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true)"
fi
[ -n "$REPO" ] || { echo "runner-loop-container: cannot determine the repo — set GH_REPO." >&2; exit 2; }

# A registration token lives ~1 hour and is spent by one `--ephemeral` runner,
# so it is minted PER ITERATION rather than once. Minting up front and reusing
# it is what makes a loop die overnight with an authentication error six hours
# after the operator stopped watching.
. "$REPO_ROOT/scripts/lib/runner-token.sh"
# A failed mint is the API's bad minute far more often than a lost permission
# (2026-11-13: three registrations refused in a row, a clean token minutes
# later), so it has its OWN budget — about half an hour of trying — rather than
# spending the run-failure one, which used to stop the loop in 45 seconds.
MAX_MINT_ROUNDS=6

if [ "$CHECK" -eq 1 ]; then
    say "repo=$REPO labels=$LABELS"
    echo "  would, per iteration:"
    echo "    mint a registration token (gh api, needs admin on $REPO)"
    echo "    $ENGINE rm -f $NAME  (only if a stale container of that name exists)"
    echo "    runner-container.sh $LABELS --run --attach"
    echo "    runner-container.sh $LABELS --sweep  (in a throwaway container: the volumes are not on the host)"
    echo "    runner-store.sh --retire  (earlier designs' volumes and orphaned job dirs, once unused)"
    echo "    append the store size and free space to ${XDG_STATE_HOME:-$HOME/.local/state}/nano-ros/runner-disk-$NAME.tsv"
    echo "  on a failed mint or exit 75 (token refused): mint again, $MAX_MINT_ROUNDS rounds"
    echo "  on exit 78 (labels not true): runner-bootstrap.sh $LABELS once, then retry"
    echo "  stops on a second exit 78 in a row or $MAX_CONSECUTIVE_FAILURES failures in a row"
    echo "  stops before registering when $DRAIN_FILE exists (runner-drain.sh)"
    exit 0
fi

# A store that was never bootstrapped produces exit 78 on the FIRST iteration,
# which is correct but wastes a token and a registration to say so. Ask here,
# where the answer is free.
if ! "$ENGINE" volume inspect nros-runner-src >/dev/null 2>&1; then
    echo "runner-loop-container: the checkout volume 'nros-runner-src' does not exist." >&2
    echo "  The label gate has nothing to read, so every container would exit 78." >&2
    echo "  Provision the store once, then start this loop:" >&2
    echo "      just runner-bootstrap $LABELS" >&2
    exit 2
fi

stop() { say "stopping after $N job(s)"; exit "${1:-0}"; }

# DRAIN. Stopping the loop from outside by "check idle, then kill" races a job
# pickup: an idle runner can be handed a job in the seconds between the check
# and the kill, and the kill then fails that job (2026-12-10: a merge-group L3
# run died this way at 17:03:58Z, four seconds after the idle check). So the
# loop stops ITSELF: when this file exists at the top of an iteration, it exits
# before registering another runner, and a job already running finishes first.
# `scripts/ci/runner-drain.sh` writes it, and also takes an IDLE runner's
# registration away on GitHub, so no job can be assigned to it meanwhile.
# (DRAIN_FILE is set beside NAME, above: the --check plan prints it.)

# #5203 acceptance: disk use on the runner host stays FLAT across consecutive
# jobs. One line per finished job: the store root's size (everything the
# runner keeps: caches, SDK store, the last job's `_work`) and the backing
# disk's free space. Read it with `column -t <file>`. Never fatal.
DISK_LOG="${XDG_STATE_HOME:-$HOME/.local/state}/nano-ros/runner-disk-$NAME.tsv"
record_disk() {
    local root="${NROS_RUNNER_STORE_ROOT:-$HOME/nros-runner}" used free
    mkdir -p "$(dirname "$DISK_LOG")" 2>/dev/null || return 0
    # It runs in the background (#6193); one at a time, so a slow disk does
    # not stack `du`s. A measurement skipped is a missing row, never a stall.
    exec 8>"$DISK_LOG.lock"
    flock -n 8 || return 0
    used="$("${NROS_DEADLINE[@]}" 900 nice -n 19 du -sb "$root" 2>/dev/null | cut -f1)" || used=""
    free="$(df -B1 --output=avail "$root" 2>/dev/null | tail -1 | tr -d ' ')" || free=""
    [ -s "$DISK_LOG" ] || printf 'time\tjob\tstore_bytes\tfree_bytes\n' > "$DISK_LOG"
    printf '%s\t%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$N" "${used:-?}" "${free:-?}" >> "$DISK_LOG" || true
}
trap 'stop 0' INT TERM

say "repo=$REPO labels=$LABELS  (Ctrl-C to stop; each iteration is one job)"
# A drain file that is already there was written before this loop started:
# usually a leftover. It is honoured (a drain is an operator's intent), but
# said aloud, since otherwise a fresh loop just stops and looks broken.
if [ -e "$DRAIN_FILE" ]; then
    say "a drain file from before this loop started exists ($DRAIN_FILE):"
    say "  this loop stops at once; delete the file and start again if it is stale"
fi

while :; do
    if [ -e "$DRAIN_FILE" ]; then
        rm -f "$DRAIN_FILE"
        say "drain requested: not registering another runner"
        stop 0
    fi
    # A container of this name left behind by a previous run — a `-d` start, or
    # a kill that outran `--rm` — makes `docker run` fail on the NAME, which
    # reads like a runner problem and is not one. `-v` removes ITS anonymous
    # volumes too, which `--rm` would have removed had it run; never a global
    # `volume prune`, which on a shared host reaches other users' volumes.
    "$ENGINE" rm -fv "$NAME" >/dev/null 2>&1 || true
    # And its `_work` (runner-store.sh: a bind volume on the store root, which
    # `-v` does not remove). runner-container.sh recreates it empty on start.
    "$REPO_ROOT/scripts/ci/runner-store.sh" --drop-job "$NAME" || true
    # #5203 -- what earlier designs left (the shared `_work`, the warm fixture
    # tree) and any orphaned job dir go too, automatically, once nothing
    # mounts them: no human step keeps this host's disk bounded. Never fatal.
    "$REPO_ROOT/scripts/ci/runner-store.sh" --retire || true

    if ! TOKEN="$(nros_mint_runner_token runner-loop-container "$REPO")"; then
        MINT_FAILS=$((MINT_FAILS + 1))
        if [ "$MINT_FAILS" -ge "$MAX_MINT_ROUNDS" ]; then
            echo "runner-loop-container: no registration token after $MINT_FAILS rounds — stopping." >&2
            exit 1
        fi
        say "no token (round $MINT_FAILS of $MAX_MINT_ROUNDS); trying again in 5 minutes"
        sleep 300
        continue
    fi
    MINT_FAILS=0

    say "starting container for iteration $((N + 1))"
    RC=0
    GH_REPO="$REPO" RUNNER_TOKEN="$TOKEN" \
        "$REPO_ROOT/scripts/ci/runner-container.sh" "$LABELS" --run --attach || RC=$?

    case "$RC" in
        0)
            N=$((N + 1)); FAILS=0; HEALED=0
            say "job $N finished; sweeping"
            # Issue 2191 — IN a container. The caches live in volumes only a
            # container mounts (#5203), which the host cannot see, so the host
            # sweep this replaced swept $REPO_ROOT (the operator's own checkout)
            # and never reached the disk the jobs fill.
            GH_REPO="$REPO" "$REPO_ROOT/scripts/ci/runner-container.sh" "$LABELS" --sweep \
                || say "(sweep reported a problem — continuing)"
            # #6193 -- a measurement, not a precondition of the next job: the
            # `du` of the whole store root ran up to its 900 s deadline in
            # line, with no runner registered meanwhile.
            record_disk &
            say "job $N swept; registering the next runner"
            ;;
        75)
            # EX_TEMPFAIL: the entrypoint refused the token's SHAPE before
            # config.sh saw it. A fresh mint is the fix, so this spends the mint
            # budget, not the run-failure one.
            MINT_FAILS=$((MINT_FAILS + 1))
            if [ "$MINT_FAILS" -ge "$MAX_MINT_ROUNDS" ]; then
                echo "runner-loop-container: the container refused $MINT_FAILS tokens in a row — stopping." >&2
                exit 75
            fi
            say "the container refused the token (round $MINT_FAILS of $MAX_MINT_ROUNDS); minting again"
            sleep 60
            ;;
        78)
            # Issue 2497 — the commonest 78 is not a broken host but a moved
            # pin: a PR bumps an SDK the labels promise, and the STORE still
            # holds the old one. That is exactly what the bootstrap provisions,
            # with no privilege, so the loop runs it ONCE and tries again. It
            # used to stop here, which turned every SDK bump into a lane that
            # queued with no runner and no red until an operator happened to
            # look. A second 78 straight after a re-provision is the real
            # "this host cannot do it" — restarting again is the storm the exit
            # code exists to prevent, so that one still stops.
            if [ "$HEALED" -eq 0 ]; then
                HEALED=1
                say "the container refused to register (labels not true here);"
                say "re-provisioning the store once, then retrying"
                heal_rc=0
                NROS_RUNNER_NAME="$NAME" "$REPO_ROOT/scripts/ci/runner-bootstrap.sh" "$LABELS" || heal_rc=$?
                if [ "$heal_rc" -eq 0 ]; then
                    continue
                fi
                if [ "$heal_rc" -eq 3 ]; then
                    # GitHub #6616 — labels hold, a provisioning step failed. Register
                    # (issue 1276), but say so here, in the unit's own log.
                    echo "runner-loop-container: WARNING — re-provisioning was PARTIAL (exit 3):" >&2
                    echo "  the labels hold, so the runner registers; the failed step(s) are" >&2
                    echo "  above and recorded in the store, and runner-doctor warns each job." >&2
                    continue
                fi
                echo "runner-loop-container: re-provisioning did not make the labels true." >&2
            fi
            echo "runner-loop-container: the container refused to register — its" >&2
            echo "  labels are not true in the store it was given, and one" >&2
            echo "  re-provision did not fix it. Restarting cannot change that," >&2
            echo "  so this loop stops here. The doctor's report is above." >&2
            echo "      just runner-bootstrap $LABELS" >&2
            exit 78
            ;;
        *)
            FAILS=$((FAILS + 1))
            say "container exited $RC (failure $FAILS of $MAX_CONSECUTIVE_FAILURES in a row)"
            if [ "$FAILS" -ge "$MAX_CONSECUTIVE_FAILURES" ]; then
                echo "runner-loop-container: $FAILS consecutive failures — stopping" >&2
                echo "  rather than hammering whatever is broken. The container ran" >&2
                echo "  in the foreground, so its output is directly above this." >&2
                exit "$RC"
            fi
            sleep $((FAILS * 15))
            ;;
    esac

    [ "$ONCE" -eq 1 ] && stop 0
    [ "$MAX" -gt 0 ] && [ "$N" -ge "$MAX" ] && stop 0
done
