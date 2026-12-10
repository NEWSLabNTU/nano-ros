#!/usr/bin/env bash
# Kill the whole build subtree when a launcher dies — issue 0762.
#
# `just build-test-fixtures` is a shell script that runs `make`, which runs a
# per-platform `just`, which runs another `make`, which runs `cmake`, which runs
# `cargo`. Killing the top of that chain kills ONE process. Everything below it
# is reparented to init and keeps building: on 2026-08-23 a `kill` of the
# launcher left a `workspace-fixtures-make` and its cmake/cargo subtree running
# for ten more minutes, against sources that had already moved. Starting a new
# build then races the survivors in the same trees.
#
# The signal that kills a process group reaches every descendant, because a
# process group is INHERITED — make, just, cmake and cargo are all already in
# the launcher's group. So the fix is not a trap per launcher (there are ~10 of
# them, and the next one added would silently not have it); it is one guard at
# the OUTERMOST launcher, which every descendant is already inside.
#
# ## Nesting is the part that is easy to get wrong
#
# If each level made its own process group, killing the top group would stop
# reaching the levels below — the guard would defeat itself, and it would do so
# invisibly, which is worse than not having it. So only the outermost caller
# creates a group; `NROS_SUBTREE_GUARD` announces it to descendants, and inner
# calls run the command inline. The guard is safe to add to any launcher, and
# adding it to all of them is correct.
#
# ## What this cannot do, and what covers that
#
# SIGKILL is not trappable, so a `kill -9` of the launcher still orphans the
# tree. Nothing in a shell can prevent that. What makes the promise honest is
# the second half: the group id is recorded in a lock file, so the NEXT build
# finds the survivors and reaps them before starting (`nros_guard_reap`),
# rather than silently racing them. Trap for the ordinary case, lock for the
# violent one.
#
# Usage:
#   source scripts/build/subtree-guard.sh
#   nros_guard_exec fixtures make -j "$n" -f "$makefile"

# `nros_checkout_root` — the one marker walk (issue 1336). Sourced rather than
# reimplemented; `check-inherited-checkout-paths` refuses a second spelling.
if ! command -v nros_checkout_root >/dev/null 2>&1; then
    # shellcheck source=/dev/null
    . "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/checkout-paths.sh"
fi

# The CHECKOUT this guard is guarding — issue 1157 / phase-449 W6.
#
# The marker walk, not `git rev-parse` and not `.git`: a linked worktree's
# `.git` is a FILE (issue 1336), and `rev-parse` answers about the caller's
# repository rather than about a path. `scripts/lib/checkout-paths.sh` is the
# tree's ONE spelling of "which checkout is this"; a second one here would be
# this phase's own defect, one layer up.
#
# A caller outside any checkout keys on its cwd instead. That is not a
# fallback to the old behaviour — it still separates two such callers — it is
# the honest answer when there is no checkout to name.
_nros_guard_tree_root() {
    local root
    root="$(nros_checkout_root "$PWD" 2>/dev/null || true)"
    [ -n "$root" ] || root="$PWD"
    printf '%s' "$root"
}

# A filesystem-safe, human-readable key for one tree. The basename makes a
# stray lock attributable by eye; the checksum is what makes it UNIQUE, since
# two clones are very often both called `nano-ros`.
_nros_guard_tree_key() {
    local root="$1" sum
    sum="$(printf '%s' "$root" | cksum | awk '{print $1}')"
    printf '%s-%s' "${root##*/}" "$sum"
}

# Where the lock lives. One per NAME **per TREE**.
#
# ISSUE 1157 — it used to be one per NAME and nothing else, so
# `/tmp/nros-build-guards/fixtures.pgid` was shared by every clone on the host.
# An unrelated checkout's build then blocked this one, and the refusal said
# "Two builds in one tree corrupt each other's artifacts" — which is the reason
# the guard exists and was false of the situation it printed on. A name is not
# a key: `fixtures`, `nano-ros` and `build` are names two clones collide on.
#
# The tree is a DIRECTORY segment rather than part of the filename so
# `runner-sweep.sh` can still enumerate every tree's locks on a shared runner,
# which is a thing it legitimately wants to do.
_nros_guard_lock_path() {
    local name="$1" root tree
    root="${NROS_GUARD_LOCK_DIR:-${NROS_HOST_TMPDIR:-${TMPDIR:-/tmp}}/nros-build-guards}"
    tree="$(_nros_guard_tree_key "$(_nros_guard_tree_root)")"
    mkdir -p "$root/$tree" 2>/dev/null || true
    printf '%s/%s/%s.pgid\n' "$root" "$tree" "$name"
}

# Every live PID in process group `pgid`, excluding this shell's own tree.
#
# ZOMBIES ARE NOT MEMBERS. A reaped-but-not-yet-collected process keeps its pgid
# and stays visible to `ps` until its parent waits for it — and when the parent
# is the launcher we just killed, the zombie is reparented to PID 1, which in a
# GitHub Actions container job is `tail -f /dev/null` and never calls wait().
# There the zombies are PERMANENT, so a state-blind count reports a group that
# has fully exited as still alive: the drain loop below burns its whole 10 s and
# then SIGKILLs a group of corpses, and `nros_guard_reap` either announces a
# reap of nothing or refuses to start a build over processes that have already
# died. A zombie holds no CPU, no files and no lock; it is not something to wait
# for. → issue 0853.
_nros_guard_group_members() {
    local pgid="$1"
    ps -eo pid=,pgid=,stat= 2>/dev/null |
        awk -v g="$pgid" '$2 == g && $3 !~ /^Z/ { print $1 }'
}

# The members of a group the CALLER belongs to, minus the caller and everything
# it forked to ask.
#
#   _nros_guard_group_others <pgid> <self-pid>
#
# `_nros_guard_group_members` is right for a group the caller is OUTSIDE of,
# which is every caller but one. The lane sentinel asks about its OWN group,
# and asking forks: the `$(…)` subshells, `ps`, `awk` and `wc` are members of
# that group at the instant `ps` takes its snapshot. Measured: a shell alone in
# its group counted 6. So "only this sentinel left" could never be true, the
# drain loop ran its whole 10 s after every stop, and the sentinel lingered ~11 s
# before SIGKILLing its own group (issue 2012). Excluding `<self-pid>` and its
# descendants is exact: the sentinel starts nothing but these probes.
_nros_guard_group_others() {
    local pgid="$1" self="$2"
    ps -eo pid=,ppid=,pgid=,stat= 2>/dev/null |
        awk -v g="$pgid" -v me="$self" '
            # Zombies are dropped on read (issue 0853). The ancestry walk loses
            # nothing by it: a LIVE process never has a zombie parent, since an
            # exited parent`s children are reparented.
            $4 !~ /^Z/ { pp[$1] = $2; pg[$1] = $3 }
            END {
                for (p in pg) {
                    if (pg[p] != g || p == me) continue
                    q = p; hops = 0
                    while ((q in pp) && q != me && q > 1 && hops++ < 64) q = pp[q]
                    if (q != me) print p
                }
            }'
}

# Reap a process group left behind by a launcher that could not run its trap.
#
# Announced, never silent: a build that quietly kills processes it did not start
# is indistinguishable from one that hangs, and the thing being reaped is
# usually somebody's interrupted work.
# nros_guard_reap <name>          — this tree's lock for <name>.
# nros_guard_reap_lock <lockfile> — a NAMED lock, wherever it lives.
#
# The second exists for `runner-sweep.sh`, which enumerates every tree's locks
# on a shared runner. Before the lock was per-tree it could pass a bare name and
# the path was implied; now the path is the only thing that identifies which
# tree's build is being reaped, and recomputing it from the sweeper's own cwd
# would reap the wrong one.
nros_guard_reap() {
    nros_guard_reap_lock "$(_nros_guard_lock_path "$1")" "$1"
}

nros_guard_reap_lock() {
    local lock="$1" name="${2:-}" pgid members leader tree
    [ -n "$name" ] || { name="${lock##*/}"; name="${name%.pgid}"; }
    [ -f "$lock" ] || return 0
    local launcher
    launcher="$(awk '{print $1}' "$lock" 2>/dev/null || true)"
    pgid="$(awk '{print $2}' "$lock" 2>/dev/null || true)"
    tree="$(awk '{print $3}' "$lock" 2>/dev/null || true)"
    case "$pgid$launcher" in
        ''|*[!0-9]*) rm -f "$lock"; return 0 ;;
    esac
    members="$(_nros_guard_group_members "$pgid")"
    if [ -z "$members" ]; then
        rm -f "$lock"
        return 0
    fi
    # The discriminator is the LAUNCHER, not the payload.
    #
    # A live launcher means a build is genuinely running, and refusing is right:
    # two fixture builds in one tree corrupt each other's artifacts, and "it was
    # already broken" is how that gets misdiagnosed for hours.
    #
    # Keying on the payload leader instead would be wrong in exactly the case
    # this function exists for — after a SIGKILL of the launcher, the payload
    # leader is still very much alive, so the guard would report "already
    # running" and refuse, forever, while the orphans it should have reaped kept
    # burning the machine.
    if kill -0 "$launcher" 2>/dev/null && [ "${NROS_GUARD_FORCE:-}" != "1" ]; then
        echo "subtree-guard: a '$name' build is already running (pgid $pgid, $(printf '%s\n' "$members" | wc -l | tr -d ' ') process(es))." >&2
        echo "  Holding tree: ${tree:-<unrecorded — lock predates issue 1157>}" >&2
        echo "  This tree:    $(_nros_guard_tree_root)" >&2
        echo "  Two builds in one tree corrupt each other's artifacts, so this one refuses to start." >&2
        echo "  Wait for it, or stop it with:  kill -TERM -$pgid" >&2
        echo "  Override (only if you know that group is not really building):  NROS_GUARD_FORCE=1" >&2
        return 1
    fi
    echo "subtree-guard: reaping $(printf '%s\n' "$members" | wc -l | tr -d ' ') orphan(s) from a previous '$name' build (pgid $pgid)." >&2
    echo "  Its launcher (pid $launcher) is gone but the subtree outlived it — a SIGKILL, or a crash." >&2
    kill -TERM -"$pgid" 2>/dev/null || true
    local waited=0
    while [ "$waited" -lt 10 ]; do
        [ -z "$(_nros_guard_group_members "$pgid")" ] && break
        sleep 1
        waited=$((waited + 1))
    done
    if [ -n "$(_nros_guard_group_members "$pgid")" ]; then
        echo "subtree-guard: pgid $pgid ignored SIGTERM after ${waited}s — sending SIGKILL." >&2
        kill -KILL -"$pgid" 2>/dev/null || true
    fi
    rm -f "$lock"
    return 0
}

# Kill our own group's survivors. Called from the trap.
_nros_guard_cleanup() {
    local pgid="$1" name="$2" sig="${3:-}"
    if [ -n "$sig" ]; then
        echo "" >&2
        echo "subtree-guard: caught $sig — stopping the whole '$name' build subtree (pgid $pgid)." >&2
    fi
    kill -TERM -"$pgid" 2>/dev/null || true
    local waited=0
    while [ "$waited" -lt 10 ]; do
        [ -z "$(_nros_guard_group_members "$pgid")" ] && break
        sleep 1
        waited=$((waited + 1))
    done
    if [ -n "$(_nros_guard_group_members "$pgid")" ]; then
        kill -KILL -"$pgid" 2>/dev/null || true
    fi
    rm -f "$(_nros_guard_lock_path "$name")"
}

# Run a command such that killing THIS shell kills the command's whole subtree.
#
#   nros_guard_exec <name> <command> [args...]
#
# Returns the command's exit status. Inside an already-guarded tree it is a
# transparent passthrough — see the nesting note above.
nros_guard_exec() {
    local name="$1"
    shift
    if [ -n "${NROS_SUBTREE_GUARD:-}" ]; then
        # Already inside a guarded group. Making another one here would break
        # the outer guard's reach, which is the failure this whole file is
        # about — so do nothing but run the command.
        "$@"
        return $?
    fi
    if [ "${NROS_GUARD_DISABLE:-}" = "1" ]; then
        "$@"
        return $?
    fi
    nros_guard_reap "$name" || return 1

    # Job control gives the backgrounded command its own process group whose id
    # equals its pid, which is what makes `kill -- -PID` reach the subtree. In a
    # non-interactive shell this is the only way to get a new group without
    # exec'ing away the trap that is the point of the exercise.
    set -m
    NROS_SUBTREE_GUARD=1 "$@" &
    local pid=$!
    set +m

    # `<launcher-pid> <payload-pgid> <tree-root>` — the reaper needs the first
    # two, and which one it keys on is the whole correctness of the
    # refuse-vs-reap decision. The third is for the MESSAGE (issue 1157): a
    # refusal that cannot name the tree holding the lock sends the reader to
    # look in the wrong one, which is what this guard did for as long as the
    # lock was host-global. Third field, so the two `awk` readers are unchanged.
    printf '%s %s %s\n' "$$" "$pid" "$(_nros_guard_tree_root)" \
        > "$(_nros_guard_lock_path "$name")"
    # shellcheck disable=SC2064  # expand pid/name NOW, not at trap time
    trap "_nros_guard_cleanup $pid $name INT; exit 130" INT
    trap "_nros_guard_cleanup $pid $name TERM; exit 143" TERM
    trap "_nros_guard_cleanup $pid $name HUP; exit 129" HUP

    local rc=0
    wait "$pid" || rc=$?
    trap - INT TERM HUP
    # The command is reaped, so its group id can be RECYCLED. Killing it now
    # would eventually hit an unrelated process — so on the normal path the lock
    # is simply removed and nothing is signalled.
    rm -f "$(_nros_guard_lock_path "$name")"
    return "$rc"
}

# Run a LANE's fan-out so that stopping the lane stops the fan-out — issue 1350.
#
#   nros_guard_lane <name> <command> [args...]
#
# `nros_guard_exec` is for a BUILD: one per tree, a lock, refuse-or-reap. A CI
# lane needs neither — two lanes in one tree are legitimate (a `check fast`
# beside a `ci gate`), and a lock would turn that into a refusal — but it does
# need the subtree promise, and it needs it in TWO places the build guard does
# not reach:
#
#   * Stopping `just ci gate` sends SIGTERM to the recipe's shell only (`just`
#     forwards a signal to its direct child and no further — measured on just
#     1.51). The lane runner below that shell is not signalled at all, so it
#     was reparented and went on fanning out `-P 32` gates for minutes, while
#     the lane read as stopped. Issue 1350 found it twice.
#   * The owner itself can die untrappably (SIGKILL, or a `kill -9 -<pgid>` of
#     an OUTER group that contains the owner but not the inner group).
#
# Both are covered the same way: the command runs in its own process group with
# a SENTINEL inside that group. The sentinel watches two pids — the owner (this
# shell) and the parent the owner had when it started — and when either is
# gone it kills its own group. It lives in the group it guards, so killing the
# group kills it too and nothing is left polling. A trap covers the ordinary
# INT/TERM/HUP to the owner, faster than the sentinel's one-second poll.
#
# On a signal the owner exits 128+N after saying "NO VERDICT": a stopped lane
# must never read as success, and its partial results are not a verdict about
# the gates it did not finish.
#
# NROS_SUBTREE_GUARD is deliberately NOT exported here: a build guard nested in
# a lane (a jobserver pool under `check::build`) keeps its own lock and its own
# refusal (issue 1886). Its owner shell is a member of this lane's group, so the
# lane's kill reaches that shell and ITS trap takes its group down.
nros_guard_lane() {
    local name="$1"
    shift
    if [ "${NROS_GUARD_DISABLE:-}" = "1" ]; then
        "$@"
        return $?
    fi
    local owner="$$" watched="$PPID"
    set -m
    (
        set +m
        # Read BEFORE the `&`: a background command expands its words in the
        # child, where $BASHPID is the sentinel's own pid.
        holder="$BASHPID"
        _nros_guard_lane_sentinel "$owner" "$watched" "$holder" \
            </dev/null >/dev/null 2>&1 &
        # stdin from /dev/null: the group is not the terminal's foreground
        # group, so a step that touched the tty (nextest's key handler puts it
        # in raw mode when stdin is a terminal) would be STOPPED by SIGTTIN /
        # SIGTTOU — a hang. A gate never reads stdin.
        "$@" </dev/null
    ) &
    local pid=$!
    set +m
    # shellcheck disable=SC2064  # expand pid/name NOW, not at trap time
    trap "_nros_guard_lane_stop $pid $name INT 130" INT
    trap "_nros_guard_lane_stop $pid $name TERM 143" TERM
    trap "_nros_guard_lane_stop $pid $name HUP 129" HUP
    local rc=0
    wait "$pid" || rc=$?
    trap - INT TERM HUP
    # The sentinel outlives the command by at most one poll: it exits on its own
    # once its parent (the subshell above) is gone. It is NOT signalled here, so
    # nothing is sent to a group id that could be recycled.
    return "$rc"
}

_nros_guard_lane_stop() {
    local pid="$1" name="$2" sig="$3" code="$4"
    # Once, not per signal: an outer group's kill delivers a second TERM while
    # this runs, and re-entering would restart the drain (seen on a real stop).
    trap '' INT TERM HUP
    echo "" >&2
    echo "subtree-guard: caught SIG$sig — stopping the '$name' lane and its whole fan-out (pgid $pid)." >&2
    kill -TERM -"$pid" 2>/dev/null || true
    local waited=0
    while [ "$waited" -lt 10 ]; do
        [ -z "$(_nros_guard_group_members "$pid")" ] && break
        sleep 1
        waited=$((waited + 1))
    done
    if [ -n "$(_nros_guard_group_members "$pid")" ]; then
        kill -KILL -"$pid" 2>/dev/null || true
    fi
    echo "subtree-guard: '$name' was STOPPED by SIG$sig — NO VERDICT (exit $code)." >&2
    NROS_GUARD_CAUGHT="$sig"
    exit "$code"
}

# The sentinel. Runs inside the guarded group; `kill 0` is that group.
#
# `$3` is the subshell that holds the command; once it is gone the command
# finished on its own, and the sentinel leaves without signalling anything.
_nros_guard_lane_sentinel() {
    local owner="$1" watched="$2" holder="$3" stat
    local -a f
    while :; do
        # The holder is our parent; reparenting means it finished. Field 4 of
        # /proc/<pid>/stat, read after the `comm` field, which may hold spaces.
        read -r stat < "/proc/$BASHPID/stat" 2>/dev/null || exit 0
        read -r -a f <<<"${stat##*) }"
        [ "${f[1]:-}" = "$holder" ] || exit 0
        if ! kill -0 "$watched" 2>/dev/null; then
            # The owner's parent is gone: whoever stopped the lane stopped the
            # shell ABOVE the owner (`just` forwards to its direct child only).
            # Tell the owner, so it says NO VERDICT, then take the group down
            # in case the owner cannot.
            kill -HUP "$owner" 2>/dev/null
            break
        fi
        kill -0 "$owner" 2>/dev/null || break
        sleep 1
    done
    # Ignore our own broadcast (and the owner's), so the escalation below runs.
    trap '' TERM HUP
    kill -TERM 0 2>/dev/null
    # Read once, outside any `$(…)`: inside one, `$BASHPID` is the subshell's.
    local me="$BASHPID" grp
    grp="$(ps -o pgid= -p "$me" | tr -d ' ')"
    local waited=0
    while [ "$waited" -lt 10 ]; do
        # Only this sentinel left (or nothing): done. Not counted with
        # `_nros_guard_group_members`, which would count this probe too and
        # never reach 1 (issue 2012).
        [ -z "$(_nros_guard_group_others "$grp" "$me")" ] && exit 0
        sleep 1
        waited=$((waited + 1))
    done
    trap - TERM
    kill -KILL 0 2>/dev/null
}
