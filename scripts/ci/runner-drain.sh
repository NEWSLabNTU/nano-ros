#!/usr/bin/env bash
#
# Stop a runner loop without failing a job.
#
#   NROS_RUNNER_NAME=<name> scripts/ci/runner-drain.sh [--wait [SECONDS]] [--check]
#
# "Wait until idle, then kill" is a race: between the idle check and the kill,
# GitHub can hand the idle runner a job, and the kill fails it. On 2026-12-10
# a merge-group L3 run on host 241 died exactly so, picked up four seconds
# after the check. This script removes the race in two steps:
#
#   1. It writes the loop's DRAIN file. `runner-loop-container.sh` reads it at
#      the top of every iteration and exits there, before registering another
#      runner. A job that is running finishes first.
#   2. If the runner is registered and IDLE, it deletes the registration on
#      GitHub. From then on no job can be assigned to it. Its container then
#      exits, and the loop stops at the drain check. GitHub refuses to delete a
#      runner that is running a job, so if a job was assigned between the read
#      and the delete, the delete fails, and the drain simply waits for that
#      job instead. A busy runner is never deleted.
#
# The drain file's path comes from the running LOOP's own environment
# (XDG_STATE_HOME, HOME), so a systemd unit and this shell cannot disagree on
# it. With no loop running there is nothing to drain: no file is written (a
# file left now would stop the NEXT loop at once), and a leftover one is named.
#
# If GitHub refuses the delete and the runner is still idle, the reason is
# printed and the script exits 1 at once: such a loop stops only after its next
# job, so waiting would sit out the cap.
#
# With `--wait`, it returns once no loop for this runner name is left
# (default cap 3 hours; exit 1 at the cap, with the drain left in place).
# Then restart the loop the way it was started (on host 241:
# `systemctl --user start nros-runner-loop[-queue]`).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
. "$REPO_ROOT/scripts/lib/runner-name.sh"
. "$REPO_ROOT/scripts/lib/grep-q.sh"
NAME="$(nros_require_runner_name runner-drain)"
WAIT=0 CAP=10800 CHECK=0
while [ $# -gt 0 ]; do
    case "$1" in
        --wait) WAIT=1; case "${2:-}" in [0-9]*) CAP="$2"; shift ;; esac ;;
        --check|--dry-run) CHECK=1 ;;
        -h|--help) sed -n '2,34p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "runner-drain: unknown argument '$1'" >&2; exit 2 ;;
    esac
    shift
done
say() { echo "runner-drain: $(date -u +%FT%TZ) $*"; }

REPO="${GH_REPO:-}"
if [ -z "$REPO" ] && command -v gh >/dev/null 2>&1; then
    REPO="$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true)"
fi
[ -n "$REPO" ] || { echo "runner-drain: cannot determine the repo — set GH_REPO." >&2; exit 2; }

if [ "$CHECK" -eq 1 ]; then
    echo "would: create the drain file of each running loop named $NAME (default $(nros_runner_drain_file "$NAME"))"
    echo "       read $NAME's registration on $REPO; if idle, delete it (GitHub refuses a busy one)"
    [ "$WAIT" -eq 1 ] && echo "       wait up to ${CAP}s for the loop with NROS_RUNNER_NAME=$NAME to exit"
    exit 0
fi

# The loops of this runner name: matched on the process's OWN environment,
# because two loops on one host differ only in their name.
loops() {
    local p env
    for p in $(pgrep -u "$(id -u)" -f 'runner-loop-container\.sh' || true); do
        env="$(tr '\0' '\n' < "/proc/$p/environ" 2>/dev/null)" || continue
        if nros_grep_q -x "NROS_RUNNER_NAME=$NAME" <<<"$env"; then echo "$p"; fi
    done
}
# One variable of a process's environment ("" when unset).
env_of() { tr '\0' '\n' < "/proc/$1/environ" 2>/dev/null | sed -n "s/^$2=//p" | head -1; }

pids="$(loops)"
if [ -z "$pids" ]; then
    default="$(nros_runner_drain_file "$NAME")"
    say "no loop named $NAME is running: nothing to drain, and no drain file written"
    if [ -e "$default" ]; then
        say "  a leftover drain file exists ($default): the next loop started would stop at once;"
        say "  delete it unless that is what you want"
    fi
    exit 0
fi
for p in $pids; do
    f="$(nros_runner_drain_file "$NAME" "$(env_of "$p" XDG_STATE_HOME)" "$(env_of "$p" HOME)")"
    mkdir -p "$(dirname "$f")"
    : > "$f"
    say "drain requested for $NAME, loop $p ($f)"
done

# Step 2: take an idle registration away.
runner_row() {
    gh api --paginate "repos/$REPO/actions/runners" \
        -q ".runners[] | select(.name == \"$NAME\") | \"\(.id) \(.busy) \(.status)\"" 2>"$errf" | head -1
}
errf="$(mktemp)"; trap 'rm -f "$errf"' EXIT
if ! row="$(runner_row)"; then
    say "cannot read the runner list: $(tr '\n' ' ' < "$errf")"
    say "the loop still stops after its next job (the drain file is written)"
    exit 1
fi
if [ -z "$row" ]; then
    say "not registered right now: the loop is between jobs and stops at the drain check"
else
    read -r id busy status <<<"$row"
    if [ "$busy" = true ]; then
        say "runner $id is running a job: the loop stops after it"
    elif gh api -X DELETE "repos/$REPO/actions/runners/$id" >/dev/null 2>"$errf"; then
        say "runner $id was idle ($status): registration deleted, so no job can be assigned to it"
    else
        why="$(tr '\n' ' ' < "$errf")"
        if ! now="$(runner_row)"; then
            say "deleting runner $id failed (${why:-no reason given}), and the list cannot be read again: $(tr '\n' ' ' < "$errf")"
            exit 1
        elif [ -z "$now" ]; then
            # GitHub can apply a delete and still answer with an error (a 502).
            say "deleting runner $id reported an error (${why:-no reason given}), but the registration is gone: no job can be assigned to it"
        elif [ "$(awk '{print $2}' <<<"$now")" = true ]; then
            say "deleting runner $id was refused because a job was assigned meanwhile: the loop stops after it"
        else
            say "deleting runner $id failed and it is still idle: ${why:-no reason given}"
            say "the loop stops only after its next job; fix the cause (token scope?) and run this again"
            exit 1
        fi
    fi
fi

[ "$WAIT" -eq 1 ] || { say "the loop stops by itself; --wait to block until it has"; exit 0; }
deadline=$(( $(date +%s) + CAP ))
while [ -n "$(loops)" ]; do
    if [ "$(date +%s)" -ge "$deadline" ]; then
        say "the loop is still running after ${CAP}s (pids: $(loops | tr '\n' ' ')); the drain stays requested"
        exit 1
    fi
    sleep 15
done
say "no loop is left for $NAME"
